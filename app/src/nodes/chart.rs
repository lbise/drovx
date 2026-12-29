//! `ui.chart({ kind, data, color, label })`: one series, with a native tooltip per sample.

use rune::{LineCap, Shape, TextStyle, col, row, text};
use rune_psychoscript::{Data, HostNode, Prop};

const MAX_LABEL_BYTES: usize = 64 * 1024;

// Keep very large or small numbers compact on the axis; retain all digits on hover.
fn tick(value: f64) -> String {
    if value != 0. && !(0.001..1e6).contains(&value.abs()) {
        format!("{value:e}")
    } else {
        value.to_string()
    }
}

pub fn node(font: TextStyle) -> HostNode {
    HostNode::new("chart", move |a| {
        let kind = a.string("kind").filter(|k| matches!(*k, "line" | "bar" | "sparkline"))
            .ok_or("ui.chart needs kind: line, bar or sparkline")?;
        let bars = kind == "bar";
        let spark = kind == "sparkline";
        let color = if a.get("color").is_some() { a.string("color") } else { Some("blue") };
        let ink = color.filter(|c| !c.starts_with('#')).and_then(|c| a.palette(c))
            .ok_or("ui.chart color must be a theme colour name, not hex")?;
        let muted = a.palette("muted").unwrap();
        let grid = a.palette("border").unwrap();
        let font = font.features("'tnum' 1");
        let caption = |s: String| text(s).font(font).color(muted).truncate().a11y_hidden();
        let Some(Prop::Data(Data::List(data))) = a.get("data") else { return Err("ui.chart needs a data array".into()) };
        let n = data.len();
        // Hit targets and their tooltip and accessibility strings live outside the script's heap.
        if n > 1024 {
            return Err("ui.chart takes at most 1024 samples; aggregate the data first".into());
        }
        let label = a.string("label");
        let sample_bytes: usize = data.iter().filter_map(|d| d.get("label").as_str()).map(str::len).sum();
        if label.map_or(0, str::len) + sample_bytes > MAX_LABEL_BYTES {
            return Err(format!("ui.chart labels exceed {MAX_LABEL_BYTES} bytes in total; shorten the labels"));
        }
        let root = row().w_full().h(if spark { 32. } else { 144. }).clip_rounded(0.)
            .role("group").label(label.unwrap_or(kind).to_owned());
        if n == 0 {
            return Ok(root.center().child(text("No data").font(font).color(muted)));
        }
        let labels = !spark && n <= 8 && data.iter().any(|d| d.get("label").as_str().is_some());
        let mut plot = row().role("list").grow(1.).min_w(0.).h_full();
        let mut values = Vec::with_capacity(n);
        for (i, d) in data.iter().enumerate() {
            let v = d.as_f64().or_else(|| d.get("value").as_f64()).filter(|v| v.is_finite())
                .ok_or_else(|| format!("ui.chart data[{i}] needs a finite number or {{ label, value }}"))?;
            let name = d.get("label").as_str().filter(|s| !s.is_empty()).map(str::to_owned).unwrap_or_else(|| (i + 1).to_string());
            let tip = format!("{name}: {v}");
            let mut band = col().w_frac(1. / n as f32).h_full().role("listitem").position_in_set(i + 1, n)
                .label(tip.clone()).help(tip).help_delay(0.12).hover_fill(ink.alpha(0.10));
            if labels {
                band = band.justify_end().items_center().child(caption(name));
            }
            plot = plot.child(band);
            values.push(v);
        }

        // Bars start at zero; a flat line sits halfway up the plot.
        let start = if bars { 0. } else { values[0] };
        let lo = values.iter().copied().fold(start, f64::min);
        let hi = values.iter().copied().fold(start, f64::max);
        let lh = (font.size * 1.25).ceil();
        let footer = if labels { lh + 4. } else { 0. };
        let root = if spark {
            root
        } else {
            let axis = col().items_end().h_full().max_w(7. * font.size).pb(footer).mr(6.).child(caption(tick(hi)));
            let axis = if hi == lo { axis.justify_center() } else { axis.justify_between().child(caption(tick(lo))) };
            root.min_h(2. * lh + footer).child(axis)
        };
        Ok(root.child(plot.shape_with(move |[w, h], _| {
            // Layout padding can shrink the plot inside the minimum height. Keep room for marks.
            let plot_h = h - footer.min(h / 2.);
            let pad = if spark { 2. } else { (lh / 2.).min(plot_h / 4.) };
            let height = (plot_h - 2. * pad).max(0.);
            let y = |v: f64| {
                let fraction = if hi == lo {
                    0.5
                } else if (hi - lo).is_infinite() {
                    (hi / 2. - v / 2.) / (hi / 2. - lo / 2.)
                } else {
                    (hi - v) / (hi - lo)
                };
                pad + height * fraction as f32
            };
            let step = w / n as f32;
            let mut shape = Shape::new();
            if !spark {
                shape = shape.rect([0., y(hi), w, 1.], grid);
                if hi != lo {
                    shape = shape.rect([0., y(lo), w, 1.], grid);
                }
                if lo < 0. && hi > 0. {
                    shape = shape.rect([0., y(0.), w, 1.], grid);
                }
            }
            let points = values.iter().enumerate().map(|(i, &v)| [(i as f32 + 0.5) * step, y(v)]);
            if bars {
                let zero = y(0.);
                for [x, y] in points {
                    shape = shape.rect([x - step * 0.35, zero.min(y), step * 0.7, (zero - y).abs()], ink);
                }
                shape
            } else if n == 1 {
                let p = [w / 2., y(values[0])];
                shape.line(p, [p[0] + 0.001, p[1]], 4., LineCap::Round, ink)
            } else {
                shape.stroke(points.collect::<Vec<_>>(), 2., ink)
            }
        })))
    })
    .props(|p| matches!(p, "kind" | "data" | "color" | "label"))
}
