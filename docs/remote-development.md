# Develop on leo-srv, preview locally

Keep the working checkout at `~/gitrepo/drovx` on `leo-srv`. Use the **installed** drovx on either computer to open the server's `drovx` workspace. Start an agent there with Ctrl+Space, A. Close the client to leave it working; closing the pane ends the agent. Conversations live on the server, but unsent drafts and settings stay on each client. Don't resume a live hosted conversation in a second Pi process.

## Local preview

On each Linux client, install the normal local drovx build prerequisites, OpenSSH, `rsync` and `flock` (util-linux). The server needs `rsync` too. From a copy of this repo, install just the launcher:

```sh
install -Dm755 scripts/drovx-dev ~/.local/bin/drovx-dev
```

No client checkout is needed after that. From a **local** terminal:

```sh
drovx-dev                # pull working files, build and launch via run.sh
drovx-dev --sync         # just refresh the files, e.g. while editing a built-in JS shard
drovx-dev --version      # build and check the CLI without opening a window
```

The launcher runs code from the server as your local user. Only use a trusted checkout. It pulls uncommitted and new build inputs, not Git history or server build artifacts. Wait for edits to finish before syncing. It never pushes changes back. `~/.cache/drovx-preview/src` is **disposable**: a sync deletes files removed upstream. Cargo reuses `~/.cache/drovx-preview/target`. Re-run `drovx-dev` for Rust changes.

The preview has separate settings, drafts and a local agent-host installation under `~/.local/state/drovx-preview`. It still sees local Rex panes. Keep the working server in the installed client: starting a remote agent from the preview can replace the server's shared agent-host executable for future launches.

## Connect from another network

1. On the server, `sudo tailscale up` and complete sign-in if needed. Get its address with `tailscale ip -4`. Join the same tailnet on each client. On Arch: `sudo pacman -S tailscale rsync`, `sudo systemctl enable --now tailscaled`, then `sudo tailscale up`. Allow your devices to SSH to the server within the tailnet; no public listener or router port forwarding is needed.
2. Use regular OpenSSH over the tailnet. Put this **before** any existing `Host` rule that maps `leo-srv` to a LAN-only `.local` address in `~/.ssh/config`. Substitute the actual Tailscale IP or full MagicDNS name:

   ```sshconfig
   Host leo-srv
       HostName <server-tailscale-address>
       User leo
   ```

3. Run `ssh leo-srv` once, verifying the server's host key. Check `ssh -o BatchMode=yes leo-srv hostname` works without a prompt. In **Settings → Hosts**, edit the LAN entry to `leo-srv` rather than connecting twice. Leave port and Rex socket blank and enable **Connect on startup**. Send or save any drafts before changing aliases; their keys include the host name. For a different alias, set `DROVX_DEV_HOST` to match.
4. Try from a phone hotspot with home Wi-Fi off. On the phone itself, Tailscale plus an SSH client gives you `rex ls` and `rex block ls -s drovx` on the server. Hosted agent panes show status, not interactive chat, over a terminal.

## Show remote X11 windows locally

For a host you trust, use an SSH alias with `ForwardX11 yes` in its own `Host` section. drovx follows OpenSSH's policy, including trust and timeout, without a separate setting. Check the alias from the desktop that launches drovx:

```sh
xdpyinfo >/dev/null                         # local X server or XWayland
ssh -G leo-srv | grep '^forwardx11'
ssh -S none leo-srv 'echo "$DISPLAY"; xdpyinfo >/dev/null && echo OK'
```

The last check opens a fresh connection without forcing forwarding. Expect a remote display such as `localhost:10.0` and `OK`. If it fails, check that drovx has a local `DISPLAY`, both machines have `xauth` and `xdpyinfo`, and the server permits `X11Forwarding yes`. drovx uses GNU `timeout` (coreutils) to limit the local `ssh -G` check to three seconds. A custom remote `~/.ssh/rc` is responsible for installing the cookie via `xauth` from the data sshd supplies on stdin (see **SSHRC** in `man sshd`). Don't print or copy cookies.

Connect to the same alias in drovx. In a **new** workspace, tab, split or agent, run `xdpyinfo` and open a remote image with an X11 viewer, e.g. `feh photo.png`. Look for the image on the local desktop. Native Wayland windows aren't forwarded.

After a drop or **Disconnect**, reconnect in the same running drovx instance. Launch the viewer again in the original pane. Existing windows can close, but you don't need to export anything, replace the shell or restart Rex. Reconnect this way if untrusted forwarding times out, too.

- The local OpenSSH client must support `LogVerbose` and report both X11 acceptance and the origin of an empty test connection to the display. If the test doesn't reach this SSH master, drovx won't use that display.
- The remote machine needs Linux, Python 3, access to the login shell's initial environment under `/proc`, and X11 clients that support Linux abstract Unix sockets. Rex and the SSH login must share the user, network namespace and `/tmp`. The login runs a relay for the life of the connection. A large `unix:` display number is normal: it never follows a reused SSH display. Only a private authority **path** goes into the pane; the temporary authorization stays on the server.
- The display belongs to the drovx instance, alias, port and Rex socket that created the pane. A second client cannot take it over. If forwarding is refused, the endpoint is busy or ownership is unclear, ordinary terminal and agent work continues without forwarding. Wait ten seconds for a lost connection's relay to expire, check the plain SSH login and reconnect from the original instance.
- A pane started before this support, without forwarding, or from an instance that has since quit cannot acquire a new display automatically. Use a new pane for graphical work. Don't reuse an old `localhost:` display by hand: it may now belong to another login.

## Server recovery

Rex keeps work running through client disconnects. A reboot is different: it stops running processes. To recover **saved conversations** after a restart, use a Rex version with `resume_rules` in `rex config check --json` (tested with 1.0.2-preview.1). On Ubuntu with the Superlogical preview repository configured, first check `apt-cache policy rex` for the correct package. Schedule `sudo apt install --only-upgrade rex` when no important jobs are running; upgrading can interrupt sessions.

On the server, verify `loginctl show-user "$USER" -p Linger` says `yes` and `systemctl --user is-enabled rex.socket` says `enabled`. If needed use `loginctl enable-linger` and `systemctl --user enable rex.socket`. Don't start a second socket over a manually running Rex. After a planned reboot, connecting activates Rex. Check `rex whoami --json` for the **running** version and `pi --version` in a Rex terminal.

After starting an agent, review the restart offer in chat. Check the SSH destination, the server's `init.lua` named by `rex config check --json` and the absolute agent host path. If you trust that executable to run automatically on restored panes, **Add the line** appends the rule and reloads Rex there. **No, thanks** is remembered for that SSH destination and install path. To set this up manually instead, add the rule **once**, adjusting the absolute path:

```lua
rex.set("resume.trust.drovx_agent", { command = { "/home/leo/.local/share/drovx/drovx-agent-host", "--session", rex.match.uuid } })
```

For manual setup, run `rex config check` and only if successful `rex config reload`. A conversation needs at least one saved turn. Test with a disposable conversation before relying on recovery. Back up the server checkout and Pi histories separately; the preview cache is not a backup.
