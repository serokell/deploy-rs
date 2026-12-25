// SPDX-FileCopyrightText: 2020 Serokell <https://serokell.io/>
// SPDX-FileCopyrightText: 2020 Andreas Fuchs <asf@boinkor.net>
// SPDX-FileCopyrightText: 2021 Yannik Sander <contact@ysndr.de>
//
// SPDX-License-Identifier: MPL-2.0

use log::{debug, info, trace, warn};
use std::path::Path;
use thiserror::Error;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

use crate::{command, DeployDataDefsError, DeployDefs, ProfileInfo};

struct ActivateCommandData<'a> {
    sudo: &'a Option<String>,
    profile_info: &'a ProfileInfo,
    closure: &'a str,
    auto_rollback: bool,
    temp_path: &'a Path,
    confirm_timeout: u16,
    magic_rollback: bool,
    debug_logs: bool,
    log_dir: Option<&'a str>,
    dry_activate: bool,
    boot: bool,
    test: bool,
    no_emoji: bool,
}

fn make_ssh_addr(user: &Option<String>, hostname: &str) -> String {
    match user {
        Some(user) => format!("{}@{}", user, hostname),
        None => hostname.into(),
    }
}

/// Quotes `args` for the remote shell. `sudo` is shell syntax, so it stays as is.
fn build_remote_command(sudo: &Option<String>, args: Vec<&str>) -> Result<String, std::io::Error> {
    let command = shlex::try_join(args).map_err(std::io::Error::other)?;
    Ok(match sudo {
        Some(sudo_cmd) => format!("{} {}", sudo_cmd, command),
        None => command,
    })
}

fn build_activate_command(data: &ActivateCommandData) -> Result<String, std::io::Error> {
    let activate_rs = format!("{}/activate-rs", data.closure);
    let temp_path = data.temp_path.display().to_string();
    let confirm_timeout = data.confirm_timeout.to_string();
    let mut args = vec![activate_rs.as_str()];

    if data.no_emoji {
        args.push("--no-emoji");
    }

    if data.debug_logs {
        args.push("--debug-logs");
    }

    if let Some(log_dir) = data.log_dir {
        args.extend(["--log-dir", log_dir]);
    }

    args.extend(["activate", data.closure]);
    match data.profile_info {
        ProfileInfo::ProfilePath { profile_path } => args.extend(["--profile-path", profile_path]),
        ProfileInfo::ProfileUserAndName {
            profile_user,
            profile_name,
        } => {
            args.extend(["--profile-user", profile_user]);
            args.extend(["--profile-name", profile_name]);
        }
    }
    args.extend(["--temp-path", &temp_path]);
    args.extend(["--confirm-timeout", &confirm_timeout]);

    if data.magic_rollback {
        args.push("--magic-rollback");
    }

    if data.auto_rollback {
        args.push("--auto-rollback");
    }

    if data.dry_activate {
        args.push("--dry-activate");
    }

    if data.boot {
        args.push("--boot");
    }

    if data.test {
        args.push("--test");
    }

    build_remote_command(data.sudo, args)
}

#[test]
fn test_activation_command_builder() {
    let sudo = Some("sudo -u test".to_string());
    let profile_info = &ProfileInfo::ProfilePath {
        profile_path: "/blah/profiles/test".to_string(),
    };
    let closure = "/nix/store/blah/etc";
    let auto_rollback = true;
    let dry_activate = false;
    let boot = false;
    let test = false;
    let temp_path = Path::new("/tmp");
    let confirm_timeout = 30;
    let magic_rollback = true;
    let debug_logs = true;
    let log_dir = Some("/tmp/something.txt");

    assert_eq!(
        build_activate_command(&ActivateCommandData {
            sudo: &sudo,
            profile_info,
            closure,
            auto_rollback,
            temp_path,
            confirm_timeout,
            magic_rollback,
            debug_logs,
            log_dir,
            dry_activate,
            boot,
            test,
            no_emoji: false,
        })
        .unwrap(),
        "sudo -u test /nix/store/blah/etc/activate-rs --debug-logs --log-dir /tmp/something.txt activate /nix/store/blah/etc --profile-path /blah/profiles/test --temp-path /tmp --confirm-timeout 30 --magic-rollback --auto-rollback"
            .to_string(),
    );

    assert_eq!(
        build_activate_command(&ActivateCommandData {
            sudo: &sudo,
            profile_info,
            closure,
            auto_rollback,
            temp_path,
            confirm_timeout,
            magic_rollback,
            debug_logs,
            log_dir,
            dry_activate,
            boot,
            test,
            no_emoji: true,
        })
        .unwrap(),
        "sudo -u test /nix/store/blah/etc/activate-rs --no-emoji --debug-logs --log-dir /tmp/something.txt activate /nix/store/blah/etc --profile-path /blah/profiles/test --temp-path /tmp --confirm-timeout 30 --magic-rollback --auto-rollback"
            .to_string(),
    );
}

struct WaitCommandData<'a> {
    sudo: &'a Option<String>,
    closure: &'a str,
    temp_path: &'a Path,
    activation_timeout: Option<u16>,
    debug_logs: bool,
    log_dir: Option<&'a str>,
    no_emoji: bool,
}

fn build_wait_command(data: &WaitCommandData) -> Result<String, std::io::Error> {
    let activate_rs = format!("{}/activate-rs", data.closure);
    let temp_path = data.temp_path.display().to_string();
    let activation_timeout = data.activation_timeout.map(|x| x.to_string());
    let mut args = vec![activate_rs.as_str()];

    if data.no_emoji {
        args.push("--no-emoji");
    }

    if data.debug_logs {
        args.push("--debug-logs");
    }

    if let Some(log_dir) = data.log_dir {
        args.extend(["--log-dir", log_dir]);
    }

    args.extend(["wait", data.closure, "--temp-path", &temp_path]);

    if let Some(activation_timeout) = &activation_timeout {
        args.extend(["--activation-timeout", activation_timeout]);
    }

    build_remote_command(data.sudo, args)
}

#[test]
fn test_wait_command_builder() {
    let sudo = Some("sudo -u test".to_string());
    let closure = "/nix/store/blah/etc";
    let temp_path = Path::new("/tmp");
    let activation_timeout = Some(600);
    let debug_logs = true;
    let log_dir = Some("/tmp/something.txt");

    assert_eq!(
        build_wait_command(&WaitCommandData {
            sudo: &sudo,
            closure,
            temp_path,
            activation_timeout,
            debug_logs,
            log_dir,
            no_emoji: false,
        })
        .unwrap(),
        "sudo -u test /nix/store/blah/etc/activate-rs --debug-logs --log-dir /tmp/something.txt wait /nix/store/blah/etc --temp-path /tmp --activation-timeout 600"
            .to_string(),
    );

    assert_eq!(
        build_wait_command(&WaitCommandData {
            sudo: &sudo,
            closure,
            temp_path,
            activation_timeout,
            debug_logs,
            log_dir,
            no_emoji: true,
        })
        .unwrap(),
        "sudo -u test /nix/store/blah/etc/activate-rs --no-emoji --debug-logs --log-dir /tmp/something.txt wait /nix/store/blah/etc --temp-path /tmp --activation-timeout 600"
            .to_string(),
    );
}

struct RevokeCommandData<'a> {
    sudo: &'a Option<String>,
    closure: &'a str,
    profile_info: ProfileInfo,
    debug_logs: bool,
    log_dir: Option<&'a str>,
    no_emoji: bool,
}

fn build_revoke_command(data: &RevokeCommandData) -> Result<String, std::io::Error> {
    let activate_rs = format!("{}/activate-rs", data.closure);
    let mut args = vec![activate_rs.as_str()];

    if data.no_emoji {
        args.push("--no-emoji");
    }

    if data.debug_logs {
        args.push("--debug-logs");
    }

    if let Some(log_dir) = data.log_dir {
        args.extend(["--log-dir", log_dir]);
    }

    args.push("revoke");
    match &data.profile_info {
        ProfileInfo::ProfilePath { profile_path } => args.extend(["--profile-path", profile_path]),
        ProfileInfo::ProfileUserAndName {
            profile_user,
            profile_name,
        } => {
            args.extend(["--profile-user", profile_user]);
            args.extend(["--profile-name", profile_name]);
        }
    }

    build_remote_command(data.sudo, args)
}

#[test]
fn test_revoke_command_builder() {
    let sudo = Some("sudo -u test".to_string());
    let closure = "/nix/store/blah/etc";
    let profile_info = || ProfileInfo::ProfilePath {
        profile_path: "/nix/var/nix/per-user/user/profile".to_string(),
    };
    let debug_logs = true;
    let log_dir = Some("/tmp/something.txt");

    assert_eq!(
        build_revoke_command(&RevokeCommandData {
            sudo: &sudo,
            closure,
            profile_info: profile_info(),
            debug_logs,
            log_dir,
            no_emoji: false,
        })
        .unwrap(),
        "sudo -u test /nix/store/blah/etc/activate-rs --debug-logs --log-dir /tmp/something.txt revoke --profile-path /nix/var/nix/per-user/user/profile"
            .to_string(),
    );

    assert_eq!(
        build_revoke_command(&RevokeCommandData {
            sudo: &sudo,
            closure,
            profile_info: profile_info(),
            debug_logs,
            log_dir,
            no_emoji: true,
        })
        .unwrap(),
        "sudo -u test /nix/store/blah/etc/activate-rs --no-emoji --debug-logs --log-dir /tmp/something.txt revoke --profile-path /nix/var/nix/per-user/user/profile"
            .to_string(),
    );
}

async fn handle_sudo_stdin(
    ssh_activate_child: &mut tokio::process::Child,
    deploy_defs: &DeployDefs,
) -> Result<(), std::io::Error> {
    match ssh_activate_child.stdin.as_mut() {
        Some(stdin) => {
            let _ = stdin
                .write_all(
                    format!(
                        "{}\n",
                        deploy_defs.sudo_password.clone().unwrap_or("".to_string())
                    )
                    .as_bytes(),
                )
                .await;
            Ok(())
        }
        None => Err(std::io::Error::other(
            "Failed to open stdin for sudo command",
        )),
    }
}

#[derive(Error, Debug)]
pub enum SSHConfirmError {}

impl command::HasCommandError for SSHConfirmError {
    fn title() -> String {
        "SSH confirmation command (the server should roll back)".to_string()
    }
}

#[derive(Error, Debug)]
pub enum ConfirmProfileError {
    #[error("{0}")]
    SSHConfirm(#[from] command::CommandError<SSHConfirmError>),
}

pub async fn confirm_profile(
    deploy_data: &super::DeployData,
    deploy_defs: &super::DeployDefs,
    temp_path: &Path,
    ssh_addr: &str,
    closure: &str,
) -> Result<(), ConfirmProfileError> {
    let mut ssh_confirm_command = Command::new("ssh");
    ssh_confirm_command
        .arg(ssh_addr)
        .stdin(std::process::Stdio::piped());

    for ssh_opt in &deploy_data.merged_settings.ssh_opts {
        ssh_confirm_command.arg(ssh_opt);
    }

    let lock_path = super::make_lock_path(temp_path, closure);
    let lock_path = lock_path.display().to_string();

    let confirm_command = build_remote_command(&deploy_defs.sudo, vec!["rm", &lock_path])
        .map_err(|err| ConfirmProfileError::SSHConfirm(command::CommandError::RunError(err)))?;

    debug!(
        "Attempting to run command to confirm deployment: {}",
        confirm_command
    );

    let mut ssh_confirm_child = ssh_confirm_command
        .arg(confirm_command)
        .spawn()
        .map_err(|e| ConfirmProfileError::SSHConfirm(command::CommandError::RunError(e)))?;

    if deploy_data
        .merged_settings
        .interactive_sudo
        .unwrap_or(false)
    {
        trace!("[confirm] Piping in sudo password");
        handle_sudo_stdin(&mut ssh_confirm_child, deploy_defs)
            .await
            .map_err(|err| ConfirmProfileError::SSHConfirm(command::CommandError::RunError(err)))?;
    }

    let ssh_confirm_exit_status = ssh_confirm_child
        .wait()
        .await
        .map_err(|err| ConfirmProfileError::SSHConfirm(command::CommandError::RunError(err)))?;

    match ssh_confirm_exit_status.code() {
        Some(0) => (),
        _exit_code => {
            return Err(ConfirmProfileError::SSHConfirm(
                command::CommandError::ExitStatus(
                    ssh_confirm_exit_status,
                    format!("{:?}", ssh_confirm_command),
                ),
            ))
        }
    };

    info!("Deployment confirmed.");

    Ok(())
}

#[derive(Error, Debug)]
pub enum SSHActivateError {
    #[error("Failed to spawn activation command over SSH: {0}")]
    OtherError(std::io::Error),
    #[error("Failed to pipe to child stdin: {0}")]
    PipeError(std::io::Error),
    #[error("Activating over SSH resulted in a bad exit code: {0:?}")]
    Timeout(tokio::sync::oneshot::error::RecvError),
}

impl command::HasCommandError for SSHActivateError {
    fn title() -> String {
        "SSH activation command".to_string()
    }
}

#[derive(Error, Debug)]
pub enum SSHWaitError {}

impl command::HasCommandError for SSHWaitError {
    fn title() -> String {
        "SSH wait command".to_string()
    }
}

#[derive(Error, Debug)]
pub enum DeployProfileError {
    #[error("{0}")]
    SSHActivate(#[from] command::CommandError<SSHActivateError>),

    #[error("{0}")]
    SSHWait(#[from] command::CommandError<SSHWaitError>),

    #[error("Error confirming deployment: {0}")]
    Confirm(#[from] ConfirmProfileError),
    #[error("Deployment data invalid: {0}")]
    InvalidDeployDataDefs(#[from] DeployDataDefsError),
}

async fn forward_reader<R: tokio::io::AsyncRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    mut reader: R,
    mut writer: W,
    no_emoji: bool,
) -> std::io::Result<()> {
    const BUF_SIZE: usize = 65536;
    let prefix: &[u8] = if no_emoji {
        b"[remote]"
    } else {
        "📠".as_bytes()
    };
    let mut buf = [0u8; BUF_SIZE];

    // We could instead use None, but having '\n' here is simpler and has the same effect.
    let mut previous_byte = b'\n';
    let mut out = Vec::with_capacity(BUF_SIZE);
    loop {
        let num_bytes_read = reader.read(&mut buf[..]).await?;
        if num_bytes_read == 0 {
            return Ok(());
        }

        out.clear();
        buf[..num_bytes_read].iter().for_each(|current_byte| {
            if previous_byte == b'\n' {
                out.extend_from_slice(prefix);
                out.push(b' ');
            }
            out.push(*current_byte);
            previous_byte = *current_byte;
        });

        if let Err(err) = writer.write_all(&out[..]).await {
            // Keep draining the reader so the child on the other end of the
            // pipe never blocks trying to write more than its OS pipe buffer
            // holds, even though we can no longer show its output.
            while reader.read(&mut buf[..]).await? != 0 {}
            return Err(err);
        }
    }
}

fn warn_stdstream_task_err(stream_name: &str, stdstream_task_result: Result<(), std::io::Error>) {
    if let Err(err) = stdstream_task_result {
        warn!("Error while decoding {}: {}", stream_name, err)
    }
}

async fn read_remote_process_child(
    mut process_child: tokio::process::Child,
    demarcate: bool,
    no_emoji: bool,
) -> Result<std::process::ExitStatus, std::io::Error> {
    if !demarcate {
        return process_child.wait().await;
    }

    let stdout = process_child.stdout.take().expect("stdout piped");
    let stderr = process_child.stderr.take().expect("stderr piped");

    let stdout_task = forward_reader(stdout, tokio::io::stdout(), no_emoji);
    let stderr_task = forward_reader(stderr, tokio::io::stderr(), no_emoji);

    let (result, stdout_task_result, stderr_task_result) =
        tokio::join!(process_child.wait(), stdout_task, stderr_task);

    warn_stdstream_task_err("stdout", stdout_task_result);
    warn_stdstream_task_err("stderr", stderr_task_result);

    result
}

pub async fn deploy_profile(
    deploy_data: &super::DeployData,
    deploy_defs: &super::DeployDefs,
    closure: &str,
    dry_activate: bool,
    boot: bool,
    test: bool,
    demarcate_output: bool,
) -> Result<(), DeployProfileError> {
    deploy_profile_with_options(
        deploy_data,
        deploy_defs,
        closure,
        dry_activate,
        boot,
        test,
        demarcate_output,
        crate::OutputOptions::default(),
    )
    .await
}

/// Like `deploy_profile`, but `options` sets how the remote log lines and the
/// prefix on forwarded remote output look. With `options.emoji` false, the
/// target's `activate-rs` must support `--no-emoji`, or the remote command fails.
#[allow(clippy::too_many_arguments)]
pub async fn deploy_profile_with_options(
    deploy_data: &super::DeployData,
    deploy_defs: &super::DeployDefs,
    closure: &str,
    dry_activate: bool,
    boot: bool,
    test: bool,
    demarcate_output: bool,
    options: crate::OutputOptions,
) -> Result<(), DeployProfileError> {
    let no_emoji = !options.emoji;

    if !dry_activate {
        info!(
            "Activating profile `{}` for node `{}`",
            deploy_data.profile_name, deploy_data.node_name
        );
    }

    let temp_path: &Path = match &deploy_data.merged_settings.temp_path {
        Some(x) => x,
        None => Path::new("/tmp"),
    };

    let confirm_timeout = deploy_data.merged_settings.confirm_timeout.unwrap_or(30);

    let activation_timeout = deploy_data.merged_settings.activation_timeout;

    let magic_rollback = deploy_data.merged_settings.magic_rollback.unwrap_or(true);

    let auto_rollback = deploy_data.merged_settings.auto_rollback.unwrap_or(true);

    let self_activate_command = build_activate_command(&ActivateCommandData {
        sudo: &deploy_defs.sudo,
        profile_info: &deploy_data.get_profile_info()?,
        closure,
        auto_rollback,
        temp_path,
        confirm_timeout,
        magic_rollback,
        debug_logs: deploy_data.debug_logs,
        log_dir: deploy_data.log_dir.as_deref(),
        dry_activate,
        boot,
        test,
        no_emoji,
    })
    .map_err(|err| DeployProfileError::SSHActivate(command::CommandError::RunError(err)))?;

    debug!("Constructed activation command: {}", self_activate_command);

    let hostname = match deploy_data.cmd_overrides.hostname {
        Some(ref x) => x,
        None => &deploy_data.node.node_settings.hostname,
    };

    let ssh_addr = make_ssh_addr(&deploy_defs.ssh_user, hostname);

    let mut ssh_activate_command = Command::new("ssh");
    ssh_activate_command
        .arg(&ssh_addr)
        .stdin(std::process::Stdio::piped());
    if demarcate_output {
        // Only piped when we actually plan to drain and re-print it via
        // read_remote_process_child; otherwise leaving it inherited lets
        // output stream directly to the terminal.
        ssh_activate_command
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
    }

    for ssh_opt in &deploy_data.merged_settings.ssh_opts {
        ssh_activate_command.arg(ssh_opt);
    }

    if !magic_rollback || dry_activate || boot {
        let mut ssh_activate_child = ssh_activate_command
            .arg(self_activate_command)
            .spawn()
            .map_err(|err| {
                DeployProfileError::SSHActivate(command::CommandError::OtherError(
                    SSHActivateError::OtherError(err),
                ))
            })?;

        if deploy_data
            .merged_settings
            .interactive_sudo
            .unwrap_or(false)
        {
            trace!("[activate] Piping in sudo password");
            handle_sudo_stdin(&mut ssh_activate_child, deploy_defs)
                .await
                .map_err(|err| {
                    DeployProfileError::SSHActivate(command::CommandError::OtherError(
                        SSHActivateError::PipeError(err),
                    ))
                })?;
        }

        let ssh_activate_result =
            read_remote_process_child(ssh_activate_child, demarcate_output, no_emoji).await;

        match ssh_activate_result {
            Err(err) => {
                return Err(DeployProfileError::SSHActivate(
                    command::CommandError::RunError(err),
                ))
            }
            Ok(ssh_activate_exit_status) => {
                match ssh_activate_exit_status.code() {
                    Some(0) => (),
                    _exit_code => {
                        return Err(DeployProfileError::SSHActivate(
                            command::CommandError::ExitStatus(
                                ssh_activate_exit_status,
                                format!("{:?}", ssh_activate_command),
                            ),
                        ))
                    }
                };
            }
        }

        if dry_activate {
            info!("Completed dry-activate!");
        } else if boot {
            info!("Success activating for next boot, done!");
        } else {
            info!("Success activating, done!");
        }
    } else {
        let self_wait_command = build_wait_command(&WaitCommandData {
            sudo: &deploy_defs.sudo,
            closure,
            temp_path,
            activation_timeout,
            debug_logs: deploy_data.debug_logs,
            log_dir: deploy_data.log_dir.as_deref(),
            no_emoji,
        })
        .map_err(|err| DeployProfileError::SSHWait(command::CommandError::RunError(err)))?;

        debug!("Constructed wait command: {}", self_wait_command);

        let mut ssh_activate_child = ssh_activate_command
            .arg(self_activate_command)
            .spawn()
            .map_err(|err| {
                DeployProfileError::SSHActivate(command::CommandError::OtherError(
                    SSHActivateError::OtherError(err),
                ))
            })?;

        if deploy_data
            .merged_settings
            .interactive_sudo
            .unwrap_or(false)
        {
            trace!("[activate] Piping in sudo password");
            handle_sudo_stdin(&mut ssh_activate_child, deploy_defs)
                .await
                .map_err(|err| {
                    DeployProfileError::SSHActivate(command::CommandError::OtherError(
                        SSHActivateError::PipeError(err),
                    ))
                })?;
        }

        info!("Creating activation waiter");

        let mut ssh_wait_command = Command::new("ssh");
        ssh_wait_command
            .arg(&ssh_addr)
            .stdin(std::process::Stdio::piped());
        if demarcate_output {
            ssh_wait_command
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
        }

        for ssh_opt in &deploy_data.merged_settings.ssh_opts {
            ssh_wait_command.arg(ssh_opt);
        }

        let (send_activate, recv_activate) = tokio::sync::oneshot::channel();
        let (send_activated, recv_activated) = tokio::sync::oneshot::channel();

        let thread = tokio::spawn(async move {
            let ssh_activate_result =
                read_remote_process_child(ssh_activate_child, demarcate_output, no_emoji).await;

            let maybe_err = match ssh_activate_result {
                Err(err) => Some(DeployProfileError::SSHActivate(
                    command::CommandError::RunError(err),
                )),
                Ok(ref exit_status) => match exit_status.code() {
                    Some(0) => None,
                    _exit_code => Some(DeployProfileError::SSHActivate(
                        command::CommandError::ExitStatus(
                            *exit_status,
                            format!("{:?}", ssh_activate_command),
                        ),
                    )),
                },
            };

            if let Some(err) = maybe_err {
                // The receiver is gone if the main task already returned; that is fine.
                let _ = send_activate.send(err);
            }

            let _ = send_activated.send(());
        });

        let mut ssh_wait_child = ssh_wait_command
            .arg(self_wait_command)
            .spawn()
            .map_err(|err| DeployProfileError::SSHWait(command::CommandError::RunError(err)))?;

        if deploy_data
            .merged_settings
            .interactive_sudo
            .unwrap_or(false)
        {
            trace!("[wait] Piping in sudo password");
            handle_sudo_stdin(&mut ssh_wait_child, deploy_defs)
                .await
                .map_err(|err| {
                    DeployProfileError::SSHActivate(command::CommandError::OtherError(
                        SSHActivateError::PipeError(err),
                    ))
                })?;
        }

        tokio::select! {
            x = read_remote_process_child(ssh_wait_child, demarcate_output, no_emoji) => {
                debug!("Wait command ended");
                let status = x.map_err(|err| DeployProfileError::SSHWait(command::CommandError::RunError(err)))?;
                match status.code() {
                    Some(0) => (),
                    _exit_code => return Err(DeployProfileError::SSHWait(
                        command::CommandError::ExitStatus(status, format!("{:?}", ssh_wait_command))
                    )),
                };
            },
            x = recv_activate => {
                match x {
                    Ok(err) => {
                        debug!("Activate command exited with an error");
                        return Err(err);
                    }
                    // The sender was dropped without sending an error, which means
                    // activation finished successfully before the wait command returned.
                    Err(_) => debug!("Activation finished before the wait command returned"),
                }
            },
        }

        info!("Success activating, attempting to confirm activation");

        let c = confirm_profile(deploy_data, deploy_defs, temp_path, &ssh_addr, closure).await;
        recv_activated.await.map_err(|x| {
            DeployProfileError::SSHActivate(command::CommandError::OtherError(
                SSHActivateError::Timeout(x),
            ))
        })?;
        c?;

        thread.await.map_err(|x| {
            DeployProfileError::SSHActivate(command::CommandError::RunError(x.into()))
        })?;
    }

    Ok(())
}

#[derive(Error, Debug)]
pub enum SSHRevokeError {
    #[error("Failed to spawn revocation command over SSH: {0}")]
    SpawnRevokeError(std::io::Error),
}

impl command::HasCommandError for SSHRevokeError {
    fn title() -> String {
        "SSH revoke command".to_string()
    }
}

#[derive(Error, Debug)]
pub enum RevokeProfileError {
    #[error("{0}")]
    SSHRevoke(#[from] command::CommandError<SSHRevokeError>),

    #[error("Deployment data invalid: {0}")]
    InvalidDeployDataDefs(#[from] DeployDataDefsError),
}
pub async fn revoke(
    deploy_data: &crate::DeployData,
    deploy_defs: &crate::DeployDefs,
    closure: &str,
    demarcate_output: bool,
) -> Result<(), RevokeProfileError> {
    revoke_with_options(
        deploy_data,
        deploy_defs,
        closure,
        demarcate_output,
        crate::OutputOptions::default(),
    )
    .await
}

/// Like `revoke`, but `options` sets how the remote log lines and the prefix
/// on forwarded remote output look. With `options.emoji` false, the target's
/// `activate-rs` must support `--no-emoji`, or the remote command fails.
pub async fn revoke_with_options(
    deploy_data: &crate::DeployData,
    deploy_defs: &crate::DeployDefs,
    closure: &str,
    demarcate_output: bool,
    options: crate::OutputOptions,
) -> Result<(), RevokeProfileError> {
    let no_emoji = !options.emoji;

    let self_revoke_command = build_revoke_command(&RevokeCommandData {
        sudo: &deploy_defs.sudo,
        closure,
        profile_info: deploy_data.get_profile_info()?,
        debug_logs: deploy_data.debug_logs,
        log_dir: deploy_data.log_dir.as_deref(),
        no_emoji,
    })
    .map_err(|err| RevokeProfileError::SSHRevoke(command::CommandError::RunError(err)))?;

    debug!("Constructed revoke command: {}", self_revoke_command);

    let hostname = match deploy_data.cmd_overrides.hostname {
        Some(ref x) => x,
        None => &deploy_data.node.node_settings.hostname,
    };

    let ssh_addr = make_ssh_addr(&deploy_defs.ssh_user, hostname);

    let mut ssh_revoke_command = Command::new("ssh");
    ssh_revoke_command
        .arg(&ssh_addr)
        .stdin(std::process::Stdio::piped());
    if demarcate_output {
        ssh_revoke_command
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
    }

    for ssh_opt in &deploy_data.merged_settings.ssh_opts {
        ssh_revoke_command.arg(ssh_opt);
    }

    let mut ssh_revoke_child = ssh_revoke_command
        .arg(self_revoke_command)
        .spawn()
        .map_err(|err| {
            RevokeProfileError::SSHRevoke(command::CommandError::OtherError(
                SSHRevokeError::SpawnRevokeError(err),
            ))
        })?;

    if deploy_data
        .merged_settings
        .interactive_sudo
        .unwrap_or(false)
    {
        trace!("[revoke] Piping in sudo password");
        handle_sudo_stdin(&mut ssh_revoke_child, deploy_defs)
            .await
            .map_err(|err| RevokeProfileError::SSHRevoke(command::CommandError::RunError(err)))?;
    }

    let ssh_revoke_result =
        read_remote_process_child(ssh_revoke_child, demarcate_output, no_emoji).await;
    match ssh_revoke_result {
        Err(x) => Err(RevokeProfileError::SSHRevoke(
            command::CommandError::RunError(x),
        )),
        Ok(ref exit_status) => match exit_status.code() {
            Some(0) => Ok(()),
            _exit_code => Err(RevokeProfileError::SSHRevoke(
                command::CommandError::ExitStatus(
                    *exit_status,
                    format!("{:?}", ssh_revoke_command),
                ),
            )),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_forward_reader_prefixes_each_line() {
        let mut out = Vec::new();
        forward_reader(&b"hello\nworld\n"[..], &mut out, false)
            .await
            .unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "📠 hello\n📠 world\n");
    }

    #[tokio::test]
    async fn test_forward_reader_prefixes_last_line_without_trailing_newline() {
        let mut out = Vec::new();
        forward_reader(&b"hello\nworld"[..], &mut out, false)
            .await
            .unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "📠 hello\n📠 world");
    }

    #[tokio::test]
    async fn test_forward_reader_empty_input() {
        let mut out = Vec::new();
        forward_reader(&b""[..], &mut out, false).await.unwrap();
        assert!(out.is_empty());
    }

    #[tokio::test]
    async fn test_forward_reader_prefixes_blank_lines_between_content() {
        let mut out = Vec::new();
        forward_reader(&b"a\n\n\nb\n"[..], &mut out, false)
            .await
            .unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "📠 a\n📠 \n📠 \n📠 b\n");
    }

    #[tokio::test]
    async fn test_forward_reader_prefixes_leading_newline() {
        let mut out = Vec::new();
        forward_reader(&b"\nfoo\n"[..], &mut out, false)
            .await
            .unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "📠 \n📠 foo\n");
    }

    #[tokio::test]
    async fn test_forward_reader_long_line_split_across_many_reads() {
        let (mut writer, reader) = tokio::io::duplex(4);
        let input: Vec<u8> = (0..500).map(|_| b'x').collect();
        let expected_body = String::from_utf8(input.clone()).unwrap();

        let write_task = tokio::spawn(async move {
            writer.write_all(&input).await.unwrap();
        });

        let mut out = Vec::new();
        forward_reader(reader, &mut out, false).await.unwrap();
        write_task.await.unwrap();

        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("📠 {}", expected_body)
        );
    }

    #[tokio::test]
    async fn test_forward_reader_no_emoji_prefixes_each_line() {
        let mut out = Vec::new();
        forward_reader(&b"hello\n\nworld"[..], &mut out, true)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "[remote] hello\n[remote] \n[remote] world"
        );
    }

    #[tokio::test]
    async fn test_forward_reader_no_emoji_newline_split_across_reads() {
        let (mut writer, reader) = tokio::io::duplex(1);

        let write_task = tokio::spawn(async move {
            writer.write_all(b"abc\ndef\n").await.unwrap();
        });

        let mut out = Vec::new();
        forward_reader(reader, &mut out, true).await.unwrap();
        write_task.await.unwrap();

        assert_eq!(
            String::from_utf8(out).unwrap(),
            "[remote] abc\n[remote] def\n"
        );
    }

    #[tokio::test]
    async fn test_forward_reader_newline_split_across_reads() {
        let (mut writer, reader) = tokio::io::duplex(1);
        let input = b"abc\ndef\n".to_vec();

        let write_task = tokio::spawn(async move {
            writer.write_all(&input).await.unwrap();
        });

        let mut out = Vec::new();
        forward_reader(reader, &mut out, false).await.unwrap();
        write_task.await.unwrap();

        assert_eq!(String::from_utf8(out).unwrap(), "📠 abc\n📠 def\n");
    }

    struct AlwaysFailWriter;

    impl tokio::io::AsyncWrite for AlwaysFailWriter {
        fn poll_write(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            _buf: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            std::task::Poll::Ready(Err(std::io::Error::other("write always fails")))
        }

        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn test_forward_reader_drains_reader_after_write_failure() {
        // Regression test: if the local write fails, forward_reader must
        // keep draining the reader until EOF instead of abandoning it, so
        // the remote child on the other end of the pipe never blocks on a
        // full OS pipe buffer.
        let (mut writer, reader) = tokio::io::duplex(4);
        let input: Vec<u8> = (0..5000).map(|_| b'x').collect();

        let write_task = tokio::spawn(async move {
            writer.write_all(&input).await.unwrap();
        });

        let result = forward_reader(reader, AlwaysFailWriter, false).await;
        assert!(result.is_err(), "the write error must still be reported");

        // If forward_reader stopped draining after the first write failure,
        // the duplex's bounded buffer (capacity 4) would fill up and this
        // would hang forever instead of completing.
        tokio::time::timeout(std::time::Duration::from_secs(5), write_task)
            .await
            .expect("reader was not fully drained after the write failure")
            .unwrap();
    }

    /// Lets `sh` split `command` and returns each argument as `<arg>`.
    fn shell_args(command: Result<String, std::io::Error>) -> String {
        let output = std::process::Command::new("sh")
            .args(["-c", &format!("printf '<%s>' {}", command.unwrap())])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    }

    #[test]
    fn test_remote_commands_quote_values() {
        let [closure, temp_path, log_dir, profile_path, profile_user, profile_name] =
            ["closure", "temp", "log", "path", "user", "name"]
                .map(|value| format!("{value} 'a' \"b\" $(echo c)"));

        let sudo = Some("sudo -S -p \"\"".to_string());
        assert_eq!(
            shell_args(build_remote_command(&sudo, vec!["rm", &temp_path])),
            format!("<sudo><-S><-p><><rm><{temp_path}>")
        );

        assert_eq!(
            shell_args(build_wait_command(&WaitCommandData {
                sudo: &None,
                closure: &closure,
                temp_path: Path::new(&temp_path),
                activation_timeout: None,
                debug_logs: false,
                log_dir: Some(&log_dir),
                no_emoji: false,
            })),
            format!("<{closure}/activate-rs><--log-dir><{log_dir}><wait><{closure}><--temp-path><{temp_path}>")
        );

        for (profile_args, profile_info) in [
            (
                format!("<--profile-path><{profile_path}>"),
                ProfileInfo::ProfilePath { profile_path },
            ),
            (
                format!("<--profile-user><{profile_user}><--profile-name><{profile_name}>"),
                ProfileInfo::ProfileUserAndName {
                    profile_user,
                    profile_name,
                },
            ),
        ] {
            assert_eq!(
                shell_args(build_activate_command(&ActivateCommandData {
                    sudo: &None,
                    profile_info: &profile_info,
                    closure: &closure,
                    auto_rollback: false,
                    temp_path: Path::new(&temp_path),
                    confirm_timeout: 30,
                    magic_rollback: false,
                    debug_logs: false,
                    log_dir: Some(&log_dir),
                    dry_activate: true,
                    boot: true,
                    test: true,
                    no_emoji: false,
                })),
                format!("<{closure}/activate-rs><--log-dir><{log_dir}><activate><{closure}>{profile_args}<--temp-path><{temp_path}><--confirm-timeout><30><--dry-activate><--boot><--test>")
            );
            assert_eq!(
                shell_args(build_revoke_command(&RevokeCommandData {
                    sudo: &None,
                    closure: &closure,
                    profile_info,
                    debug_logs: false,
                    log_dir: Some(&log_dir),
                    no_emoji: false,
                })),
                format!("<{closure}/activate-rs><--log-dir><{log_dir}><revoke>{profile_args}")
            );
        }
    }

    #[test]
    fn test_remote_command_rejects_nul() {
        assert!(build_remote_command(&None, vec!["rm", "/tmp/a\0b"]).is_err());
    }
}
