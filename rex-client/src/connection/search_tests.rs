//! Drive the real pane worker. Only the ticket issuer and Rex data socket are fakes.
use super::*;
use crate::terminal::copy_mode::{CopyModeInput, CopyModeOp};

struct Pane {
    listener: TcpListener,
    tickets: flume::Receiver<HostCommand>,
    commands: flume::Sender<DataCommand>,
    model: Arc<Mutex<Model>>,
    wake: flume::Receiver<()>,
}

type Socket = WebSocketStream<TcpStream>;

async fn with_pane(cols: u16, rows: u16, text: &str, test: impl AsyncFnOnce(&Pane, Socket)) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (host, tickets) = flume::unbounded();
    let (commands, rx) = flume::unbounded();
    let (wake_tx, wake) = flume::bounded(1);
    let pane = Pane {
        listener,
        tickets,
        commands,
        model: Arc::default(),
        wake,
    };
    let shared = PaneShared {
        model: pane.model.clone(),
        wake: wake_tx,
        host_wake: title_wake::HostWake::new(flume::bounded(1).0),
    };
    let worker = run_data(
        endpoint,
        SESSION.into(),
        "block:find".into(),
        host,
        rx,
        shared,
    );
    let scenario = async {
        let mut socket = pane.connect().await;
        snapshot(&mut socket, cols, rows, text).await;
        pane.frame(|_| true).await;
        test(&pane, socket).await;
    };
    tokio::select! {
        _ = worker => panic!("pane worker exited early"),
        result = tokio::time::timeout(Duration::from_secs(15), scenario) => result.unwrap(),
    }
}

async fn snapshot(socket: &mut Socket, cols: u16, rows: u16, text: &str) {
    let mut source = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
        cols,
        rows,
        max_scrollback: 64 << 20,
    })
    .unwrap();
    source.vt_write(text.as_bytes());
    let bytes = ghostty_vt::snapshot::encode(&source).unwrap();
    socket
        .send(Message::Binary(bytes.to_vec().into()))
        .await
        .unwrap();
}

impl Pane {
    async fn connect(&self) -> Socket {
        let HostCommand::Ticket { reply, .. } = self.tickets.recv_async().await.unwrap() else {
            panic!("expected ticket request");
        };
        assert!(
            reply
                .send(Ok(TerminalTicket {
                    token: "AAAAAAAAAAAAAAAAAAAAAA".into(),
                    bundled: false,
                }))
                .is_ok()
        );
        let mut ws = accept(&self.listener, wire::PROTOCOL).await;
        ws.get_ref().set_nodelay(true).unwrap();
        assert_eq!(ws.next().await.unwrap().unwrap().into_data()[0], 1);
        let mut welcome = vec![0u8; 32];
        welcome[0] = 0x81;
        welcome[24] = 1;
        ws.send(Message::Binary(welcome.into())).await.unwrap();
        ws
    }

    fn send(&self, command: DataCommand) {
        self.commands.send(command).unwrap();
    }

    fn search(&self, id: u64, needle: &str) {
        self.send(DataCommand::Search(search::Query::new(id, needle)));
    }

    fn copy(&self, revision: u64, op: CopyModeOp) {
        self.send(DataCommand::CopyMode(CopyModeInput {
            generation: self.model.lock().unwrap().restore_generation,
            epoch: 1,
            revision,
            visible_rows: None,
            op,
        }));
    }

    async fn frame(&self, pred: impl Fn(&Frame) -> bool) -> Arc<Frame> {
        loop {
            {
                let m = self.model.lock().unwrap();
                assert_eq!(m.notice, None);
                if let Some(frame) = &m.frame
                    && pred(frame)
                {
                    return frame.clone();
                }
            }
            self.wake.recv_async().await.unwrap();
        }
    }

    async fn results(&self, id: u64, complete: bool) -> Arc<Frame> {
        self.frame(|f| {
            f.search
                .as_ref()
                .is_some_and(|s| s.query_id == id && s.complete == complete)
        })
        .await
    }
}

fn selected(frame: &Frame, index: usize, total: usize, text: &str) {
    let search = frame.search.as_ref().unwrap();
    assert_eq!((search.index, search.total), (Some(index), total));
    let hit = search.selected.expect("selected match must be visible");
    assert!(search.matches.contains(&hit));
    let line: String = frame.cells[usize::from(hit.start.1)]
        .iter()
        .map(|c| c.text.as_str())
        .collect();
    assert_eq!(line.trim_end(), text);
    if let Some(copy) = frame.copy {
        assert_eq!(copy.cursor, hit.start);
    }
}

fn log() -> String {
    "log line\r\n".repeat(20_000)
}

async fn replace_during_step(pane: &Pane, ws: &mut Socket) {
    // Hold rendering until the worker has read the replacement. Otherwise a slow
    // socket can let the scan finish before the next frame includes the redraw.
    pane.send(DataCommand::Visible(false));
    pane.send(DataCommand::SearchStep(true));
    let output = format!("\r\x1b[2Kdone{}\r\nalpha later", "\r\nlog".repeat(24));
    ws.send(Message::Binary(output.into_bytes().into()))
        .await
        .unwrap();
    ws.send(Message::Ping(Default::default())).await.unwrap();
    assert!(matches!(ws.next().await, Some(Ok(Message::Pong(_)))));
    // Advance one render tick at a time, even when scanning takes longer than 16 ms.
    tokio::time::pause();
    pane.send(DataCommand::Visible(true));
}

#[tokio::test]
async fn find_keeps_enter_when_the_newest_hit_is_replaced_without_copy_mode() {
    let text = log() + "alpha older\r\nalpha newest";
    with_pane(120, 24, &text, async |pane, mut ws| {
        pane.search(1, "alpha");
        pane.results(1, false).await;
        replace_during_step(pane, &mut ws).await;
        let frame = pane.results(1, true).await;
        assert!(frame.copy.is_none());
        selected(&frame, 1, 2, "alpha older");
        pane.send(DataCommand::SearchStep(false));
        let newer = pane
            .frame(|f| f.search.as_ref().unwrap().index == Some(0))
            .await;
        selected(&newer, 0, 2, "alpha later");
    })
    .await;
}

#[tokio::test]
async fn replacing_the_newest_hit_and_refreshing_copy_mode_keeps_enter() {
    let text = log() + "alpha older\r\nalpha newest";
    with_pane(120, 24, &text, async |pane, mut ws| {
        pane.copy(1, CopyModeOp::Begin);
        pane.search(11, "alpha");
        let partial = pane.results(11, false).await;
        assert_eq!(partial.search.as_ref().unwrap().index, Some(0));
        pane.copy(2, CopyModeOp::ToMatch);
        replace_during_step(pane, &mut ws).await;
        // Refresh after the worker has consumed the replacement, still mid-scan.
        let replaced = pane
            .frame(|f| {
                f.cells.iter().any(|row| {
                    row.iter()
                        .map(|c| c.text.as_str())
                        .collect::<String>()
                        .starts_with("done")
                })
            })
            .await;
        assert!(!replaced.search.as_ref().unwrap().complete);
        pane.copy(3, CopyModeOp::ToMatch);
        let frame = pane.results(11, true).await;
        assert!(frame.copy.is_some());
        assert_eq!(frame.selection_revision, 3);
        selected(&frame, 1, 2, "alpha older");
    })
    .await;
}

#[tokio::test]
async fn replacement_discards_old_steps_and_identifies_repeated_queries_without_copy_mode() {
    let text = format!("a first\r\n{}ab middle\r\na newest", log());
    with_pane(120, 24, &text, async |pane, _ws| {
        pane.search(7, "a");
        pane.results(7, false).await;
        pane.send(DataCommand::SearchStep(true));
        pane.search(8, "ab");
        let partial = pane.results(8, false).await;
        selected(&partial, 0, 1, "ab middle");
        pane.send(DataCommand::SearchStep(true));
        pane.search(9, "a");
        pane.send(DataCommand::SearchStep(true));
        let partial = pane.results(9, false).await;
        selected(&partial, 0, 2, "a newest");
        let frame = pane.results(9, true).await;
        assert!(frame.copy.is_none());
        selected(&frame, 1, 3, "ab middle");
        // The next older hit is deep in scrollback.
        pane.send(DataCommand::SearchStep(true));
        let frame = pane
            .frame(|f| f.search.as_ref().unwrap().index == Some(2))
            .await;
        selected(&frame, 2, 3, "a first");
    })
    .await;
}

#[tokio::test]
async fn enter_before_or_after_zero_hits_does_not_step_on_later_output() {
    with_pane(48, 10, "waiting", async |pane, mut ws| {
        pane.search(1, "error");
        pane.send(DataCommand::SearchStep(true));
        let empty = pane.results(1, true).await;
        assert_eq!(empty.search.as_ref().unwrap().total, 0);
        pane.send(DataCommand::SearchStep(true));
        // Wait for the step's frame before delivering the next batch.
        pane.frame(|f| !std::ptr::eq(f, &*empty)).await;
        let output = format!(
            "\r\nerror earlier{}\r\nerror latest\r\n",
            "\r\nlog".repeat(14)
        );
        ws.send(Message::Binary(output.into_bytes().into()))
            .await
            .unwrap();
        let frame = pane.frame(|f| f.search.as_ref().unwrap().total == 2).await;
        selected(&frame, 0, 2, "error latest");
        pane.send(DataCommand::SearchStep(true));
        let frame = pane
            .frame(|f| f.search.as_ref().unwrap().index == Some(1))
            .await;
        selected(&frame, 1, 2, "error earlier");
    })
    .await;
}

#[tokio::test]
async fn pending_step_survives_failed_resume_and_fresh_snapshot() {
    with_pane(48, 10, "old", async |pane, _ws| {
        pane.search(3, "hit");
        pane.send(DataCommand::SearchStep(true));
        pane.send(DataCommand::SearchStep(false));
        pane.send(DataCommand::SearchStep(false));
        pane.send(DataCommand::Reconnect);
        let mut resume = accept(&pane.listener, wire::PROTOCOL).await;
        assert_eq!(resume.next().await.unwrap().unwrap().into_data()[0], 2);
        resume
            .send(Message::Binary(vec![0x82, 1].into()))
            .await
            .unwrap();
        let mut fresh = pane.connect().await;
        snapshot(&mut fresh, 48, 10, "hit one\r\nhit two\r\nhit three").await;
        let frame = pane.results(3, true).await;
        selected(&frame, 2, 3, "hit one");
    })
    .await;
}

#[tokio::test]
async fn resize_requires_a_new_first_scan_before_stepping() {
    let text = format!(
        "hit older\r\n{}hit newest\r\n{}",
        "log\r\n".repeat(1_000),
        "log\r\n".repeat(19_000)
    );
    let resize = |cols, rows| {
        format!("\x1b_rex1;1;{{\"type\":\"resize\",\"cols\":{cols},\"rows\":{rows}}}\x1b\\")
    };
    for (batch, cols) in [
        (resize(100, 20), 100),
        (resize(119, 24) + &resize(120, 24), 120),
    ] {
        with_pane(120, 24, &text, async |pane, mut ws| {
            pane.search(1, "hit");
            // Expedite the first scan without changing the final selection.
            pane.send(DataCommand::SearchStep(true));
            pane.send(DataCommand::SearchStep(false));
            let before = pane.results(1, true).await;
            selected(&before, 0, 2, "hit newest");
            ws.send(Message::Binary(batch.into_bytes().into()))
                .await
                .unwrap();
            let partial = pane.frame(|f| !std::ptr::eq(f, &*before)).await;
            assert_eq!(partial.cols, cols);
            assert!(!partial.search.as_ref().unwrap().complete);
            assert!(partial.search.as_ref().unwrap().total < 2);
            pane.send(DataCommand::SearchStep(true));
            selected(&*pane.results(1, true).await, 1, 2, "hit older");
        })
        .await;
    }
}

#[tokio::test]
async fn new_output_across_restored_pages_keeps_newest_first_order() {
    with_pane(120, 40, "waiting", async |pane, mut ws| {
        pane.search(1, "error");
        pane.results(1, true).await;
        let lines: String = (1..=64).map(|n| format!("\r\nerror {n}")).collect();
        ws.send(Message::Binary(lines.into_bytes().into()))
            .await
            .unwrap();
        let frame = pane.frame(|f| f.search.as_ref().unwrap().total == 64).await;
        selected(&frame, 0, 64, "error 64");
        ws.send(Message::Binary(b"\r\nerror 65".to_vec().into()))
            .await
            .unwrap();
        let frame = pane.frame(|f| f.search.as_ref().unwrap().total == 65).await;
        selected(&frame, 1, 65, "error 64");

        pane.search(2, "");
        pane.search(3, "error");
        pane.send(DataCommand::SearchStep(true));
        selected(&*pane.results(3, true).await, 1, 65, "error 64");
        pane.send(DataCommand::SearchStep(false));
        let frame = pane
            .frame(|f| f.search.as_ref().unwrap().index == Some(0))
            .await;
        selected(&frame, 0, 65, "error 65");
    })
    .await;
}

#[tokio::test]
async fn viewport_commands_cancel_queued_steps() {
    with_pane(48, 10, "one\r\ntwo\r\nthree", async |pane, _ws| {
        for (id, command) in [
            (1, DataCommand::Scroll(-1)),
            (2, DataCommand::PromptStep(true)),
            (3, DataCommand::Bottom),
        ] {
            pane.search(id, "e");
            pane.send(DataCommand::SearchStep(true));
            pane.send(command);
            selected(&*pane.results(id, true).await, 0, 3, "three");
        }
    })
    .await;
}

#[tokio::test]
async fn wrapping_to_a_single_hit_reveals_it_again() {
    let text = "hit\r\n".to_owned() + &"log\r\n".repeat(30);
    with_pane(48, 10, &text, async |pane, _ws| {
        pane.search(1, "hit");
        pane.results(1, true).await;
        pane.send(DataCommand::Bottom);
        pane.frame(|f| f.viewport_active).await;
        pane.send(DataCommand::SearchStep(true));
        let frame = pane
            .frame(|f| f.search.as_ref().unwrap().selected.is_some())
            .await;
        selected(&frame, 0, 1, "hit");
    })
    .await;
}

#[tokio::test]
async fn live_output_does_not_hold_back_steps_after_the_first_scan() {
    with_pane(48, 10, "hit older\r\nhit newest", async |pane, mut ws| {
        pane.search(1, "hit");
        pane.results(1, true).await;
        let stream = async {
            loop {
                ws.send(Message::Binary(b"\r\nmore output".to_vec().into()))
                    .await
                    .unwrap();
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        };
        let navigate = async {
            pane.frame(|f| f.cursor_at.is_some_and(|(_, y)| y >= 5))
                .await;
            pane.send(DataCommand::SearchStep(true));
            let frame = pane
                .frame(|f| f.search.as_ref().unwrap().index == Some(1))
                .await;
            selected(&frame, 1, 2, "hit older");
        };
        tokio::select! { _ = stream => unreachable!(), _ = navigate => {} }
    })
    .await;
}
