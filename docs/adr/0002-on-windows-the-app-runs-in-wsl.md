# On Windows, the app runs inside WSL, not as a Windows program

At work, Defender blocks unsigned Windows programs, also after the fact: an unsigned test `.exe` built on the machine ran, then was blocked minutes later by the attack surface reduction rule "Use advanced protection against ransomware". The Rex Windows alpha was flagged as a trojan until Superlogical signed it. So the app ships as a Linux build only, and on Windows it runs in WSL through WSLg; the same build serves Leo's Arch machines. Keep the code and build output on WSL's own disk, not `/mnt/c`.

## Considered options

- **Sign with Sonova's code-signing certificate** (DigiCert EV in Azure Key Vault, through AzureSignTool; see Confluence "S - Overview" in the Continuous Delivery Community space): the real fix, but it needs an app registration and approval to put "Sonova AG" on a personal tool. Revisit if the app is ever shared inside Sonova.
- **Defender exception for a dev folder:** an IT ticket, and still at the mercy of the next policy change.
- The `Sonova.pfx` in SVN is the file-based certificate that expired in July 2024; do not use it.

## Consequences

- Ubuntu's Mesa has no Vulkan driver for the Windows GPU (dozen), so under WSLg the app renders on the CPU (lavapipe): about 100 ms of CPU a frame for a full window, so every animation lags. With kisak-mesa's Mesa (`ppa:kisak/kisak-mesa`), which has dozen, drovx draws on the GPU (about 3 ms a frame) and starts again on lavapipe if it fails there; `DROVX_GPU=cpu` keeps lavapipe.
- With systemd on, WSLg's Wayland socket is not in `XDG_RUNTIME_DIR`; the shell links it there (`leo_dotfiles: dot/.zsh_work`). The app should report a missing display instead of exiting silently.
