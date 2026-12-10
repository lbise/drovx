#!/usr/bin/env bash
cd ~/gitrepo/drovx
export PATH="$HOME/.cargo/bin:$PATH"
cargo build -p drovx-agent-host && cargo run -p drovx
