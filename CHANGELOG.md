<!--
SPDX-FileCopyrightText: 2026 Serokell <https://serokell.io/>

SPDX-License-Identifier: MPL-2.0
-->

# Changelog

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- Added a `--no-emoji` flag for `deploy` and `activate`. It removes the emoji
  from log lines and progress bars. Forwarded remote output gets the `[remote]`
  prefix in place of `📠`. `deploy` passes the flag on to `activate` on the
  target. That `activate` comes from the deploy-rs version the deployed flake
  pins. If that version is older than this release, activation fails with an
  "unexpected argument" error. (#360)
- Added `OutputOptions`, and the library functions `init_logger_with_options`,
  `deploy::deploy_profile_with_options`, and `deploy::revoke_with_options` that
  take it. `init_logger`, `deploy_profile`, and `revoke` keep their 1.0.0
  signatures and print emoji as before. (#360)

### Changed

- When `sshUser` is not set, `deploy` no longer logs in as the local username.
  It passes only the hostname to `ssh` and `nix copy`, so the `User` in
  `~/.ssh/config` applies. Without such an entry, SSH still uses the local
  username. `deploy` asks `ssh -G` for the login user to decide whether
  activation needs `sudo`. (#208, #383)
- `DeployDefs::ssh_user` is now an `Option<String>`. It is `None` when `sshUser`
  is not set. (#383)
- `deploy` now copies profiles to the target over `ssh-ng://` instead of
  `ssh://`, which Lix will remove in 2.97. This runs `nix-daemon` on the target
  instead of `nix-store`, so the SSH user needs `nix-daemon` in its `PATH`. No
  running daemon service is required. (#419)

### Fixed

- Fixed auto rollback after a failed activation when magic rollback is enabled.
  Since 1.0.0, `deploy` returned before the rollback finished. Closing its SSH
  session could then stop the rollback. The target stayed on the failed
  generation while `deploy` reported that it had rolled back. (#411)
- A deployment that timed out waiting for confirmation no longer leaves its
  canary file behind, which made later deployments of the same closure report
  success while the host rolled back. (#415)
- Fixed magic rollback on macOS targets rolling back every deployment after
  `confirmTimeout`, even when `deploy` had confirmed it. `/tmp` is a symlink to
  `/private/tmp` there, and the confirmation was never noticed under the
  symlinked path. (#404)
- `--ssh-opts` is now split like a shell command line, so a quoted value such
  as `-o ProxyCommand="ssh -W %h:%p jump"` stays one argument. (#130, #347)
- `--checksigs` now works when the SSH user is trusted by the target. It was
  ignored before, so deployments that pass it with unsigned paths will now
  fail. (#419)
- `deploy` now quotes the values in the commands it runs on the target, so a
  space or quote in a path or profile name no longer breaks them. The remote
  shell no longer expands `~` or variables in `--log-dir`, a profile name, or
  `user`, except where `user` is part of the sudo command, which is still not
  quoted. (#400)

## [1.0.0] - 2026-10-19

### Added

- First versioned release of deploy-rs, and the first release on
  [crates.io](https://crates.io/crates/deploy-rs). (#407)

### Changed

- `deploy --version` and `activate --version` print the full version from
  `Cargo.toml`, `1.0.0`, instead of `1.0`. (#408)

[Unreleased]: https://github.com/serokell/deploy-rs/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/serokell/deploy-rs/releases/tag/v1.0.0
