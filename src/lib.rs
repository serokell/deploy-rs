// SPDX-FileCopyrightText: 2020 Serokell <https://serokell.io/>
// SPDX-FileCopyrightText: 2020 Andreas Fuchs <asf@boinkor.net>
// SPDX-FileCopyrightText: 2021 Yannik Sander <contact@ysndr.de>
//
// SPDX-License-Identifier: MPL-2.0

use indicatif::MultiProgress;
use rnix::{types::*, SyntaxKind::*};

use merge::Merge;

use thiserror::Error;

use flexi_logger::*;

use std::path::{Path, PathBuf};

pub fn make_lock_path(temp_path: &Path, closure: &str) -> PathBuf {
    let lock_hash = &closure["/nix/store/".len()..closure.find('-').unwrap_or(closure.len())];
    temp_path.join(format!("deploy-rs-canary-{}", lock_hash))
}

pub fn make_cancel_path(temp_path: &Path, closure: &str) -> PathBuf {
    let lock_hash = &closure["/nix/store/".len()..closure.find('-').unwrap_or(closure.len())];
    temp_path.join(format!("deploy-rs-cancel-{}", lock_hash))
}

#[cfg(test)]
mod sentinel_path_tests {
    use super::*;

    #[test]
    fn canary_and_cancel_paths_are_distinct() {
        let temp_path = Path::new("/tmp");
        let closure = "/nix/store/somehash-test";

        assert_eq!(
            make_lock_path(temp_path, closure),
            PathBuf::from("/tmp/deploy-rs-canary-somehash")
        );
        assert_eq!(
            make_cancel_path(temp_path, closure),
            PathBuf::from("/tmp/deploy-rs-cancel-somehash")
        );
    }

    #[test]
    fn cancel_path_handles_a_closure_without_a_name() {
        assert_eq!(
            make_cancel_path(Path::new("/tmp"), "/nix/store/somehash"),
            PathBuf::from("/tmp/deploy-rs-cancel-somehash")
        );
    }
}

/// Splits `--ssh-opts` like a POSIX shell, so a quoted option isn't broken
/// apart on its own spaces. Falls back to a plain space split if the
/// string isn't validly quoted.
fn parse_ssh_opts(ssh_opts: &str) -> Vec<String> {
    shlex::split(ssh_opts).unwrap_or_else(|| ssh_opts.split(' ').map(|x| x.to_owned()).collect())
}

const fn level_emoji(level: log::Level) -> &'static str {
    match level {
        log::Level::Error => "❌",
        log::Level::Warn => "⚠️",
        log::Level::Info => "ℹ️",
        log::Level::Debug => "❓",
        log::Level::Trace => "🖊️",
    }
}

fn logger_format<const EMOJI: bool>(
    logger_name: &str,
    logger_emoji: &str,
    w: &mut dyn std::io::Write,
    record: &Record,
) -> Result<(), std::io::Error> {
    let level = record.level();

    if EMOJI {
        write!(w, "{} {} ", logger_emoji, level_emoji(level))?;
    }

    write!(
        w,
        "[{}] [{}] {}",
        logger_name,
        style(level, level.to_string()),
        record.args()
    )
}

// flexi_logger's `FormatFunction` is a plain `fn` pointer and can't capture
// whether to print emoji. The const parameter fixes that at compile time, and
// `formatter_for` picks an instance at runtime. A closure can replace this
// once `FormatFunction` accepts one.

fn format_activate<const EMOJI: bool>(
    w: &mut dyn std::io::Write,
    _now: &mut DeferredNow,
    record: &Record,
) -> Result<(), std::io::Error> {
    logger_format::<EMOJI>("activate", "⭐", w, record)
}

fn format_wait<const EMOJI: bool>(
    w: &mut dyn std::io::Write,
    _now: &mut DeferredNow,
    record: &Record,
) -> Result<(), std::io::Error> {
    logger_format::<EMOJI>("wait", "👀", w, record)
}

fn format_revoke<const EMOJI: bool>(
    w: &mut dyn std::io::Write,
    _now: &mut DeferredNow,
    record: &Record,
) -> Result<(), std::io::Error> {
    logger_format::<EMOJI>("revoke", "↩️", w, record)
}

fn format_deploy<const EMOJI: bool>(
    w: &mut dyn std::io::Write,
    _now: &mut DeferredNow,
    record: &Record,
) -> Result<(), std::io::Error> {
    logger_format::<EMOJI>("deploy", "🚀", w, record)
}

fn formatter_for<const EMOJI: bool>(logger_type: &LoggerType) -> FormatFunction {
    match logger_type {
        LoggerType::Deploy => format_deploy::<EMOJI>,
        LoggerType::Activate => format_activate::<EMOJI>,
        LoggerType::Wait => format_wait::<EMOJI>,
        LoggerType::Revoke => format_revoke::<EMOJI>,
    }
}

pub fn logger_formatter_activate(
    w: &mut dyn std::io::Write,
    now: &mut DeferredNow,
    record: &Record,
) -> Result<(), std::io::Error> {
    format_activate::<true>(w, now, record)
}

pub fn logger_formatter_wait(
    w: &mut dyn std::io::Write,
    now: &mut DeferredNow,
    record: &Record,
) -> Result<(), std::io::Error> {
    format_wait::<true>(w, now, record)
}

pub fn logger_formatter_revoke(
    w: &mut dyn std::io::Write,
    now: &mut DeferredNow,
    record: &Record,
) -> Result<(), std::io::Error> {
    format_revoke::<true>(w, now, record)
}

pub fn logger_formatter_deploy(
    w: &mut dyn std::io::Write,
    now: &mut DeferredNow,
    record: &Record,
) -> Result<(), std::io::Error> {
    format_deploy::<true>(w, now, record)
}

#[cfg(test)]
mod logger_format_tests {
    use super::*;

    // flexi_logger 0.16 has no public `DeferredNow` constructor. These tests
    // call `logger_format` directly instead of the `FormatFunction`s.
    fn render<const EMOJI: bool>(name: &str, emoji: &str, level: log::Level) -> String {
        let mut out = Vec::new();
        logger_format::<EMOJI>(
            name,
            emoji,
            &mut out,
            &Record::builder()
                .args(format_args!("hello"))
                .level(level)
                .build(),
        )
        .unwrap();
        String::from_utf8(out).unwrap()
    }

    fn styled_level(level: log::Level) -> String {
        style(level, level.to_string()).to_string()
    }

    #[test]
    fn emoji_format_matches_the_1_0_0_format() {
        assert_eq!(
            render::<true>("deploy", "🚀", log::Level::Info),
            format!("🚀 ℹ️ [deploy] [{}] hello", styled_level(log::Level::Info))
        );
        assert_eq!(
            render::<true>("activate", "⭐", log::Level::Error),
            format!(
                "⭐ ❌ [activate] [{}] hello",
                styled_level(log::Level::Error)
            )
        );
    }

    #[test]
    fn no_emoji_format_drops_both_emoji() {
        assert_eq!(
            render::<false>("wait", "👀", log::Level::Warn),
            format!("[wait] [{}] hello", styled_level(log::Level::Warn))
        );
        assert_eq!(
            render::<false>("revoke", "↩️", log::Level::Trace),
            format!("[revoke] [{}] hello", styled_level(log::Level::Trace))
        );
    }
}

pub enum LoggerType {
    Deploy,
    Activate,
    Wait,
    Revoke,
}

use log::Log;

pub struct LogWrapper {
    bar: MultiProgress,
    log: Box<dyn Log>,
}

impl LogWrapper {
    pub fn new(bar: MultiProgress, log: Box<dyn Log>) -> Self {
        Self { bar, log }
    }

    pub fn try_init(self) -> Result<(), log::SetLoggerError> {
        use log::LevelFilter::*;
        let levels = [Off, Error, Warn, Info, Debug, Trace];

        for level_filter in levels.iter().rev() {
            let level = if let Some(level) = level_filter.to_level() {
                level
            } else {
                continue;
            };
            let meta = log::Metadata::builder().level(level).build();
            if self.enabled(&meta) {
                log::set_max_level(*level_filter);
                break;
            }
        }

        log::set_boxed_logger(Box::new(self))
    }
    pub fn multi(&self) -> MultiProgress {
        self.bar.clone()
    }
}

impl Log for LogWrapper {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        self.log.enabled(metadata)
    }

    fn log(&self, record: &log::Record) {
        if self.log.enabled(record.metadata()) {
            self.bar.suspend(|| self.log.log(record))
        }
    }

    fn flush(&self) {
        self.log.flush()
    }
}

/// Options for how deploy-rs formats its output.
///
/// Start from `OutputOptions::default()` and set the fields you need.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputOptions {
    /// Print emoji in log lines and in the prefix on forwarded remote output.
    /// `true` by default.
    pub emoji: bool,
}

impl Default for OutputOptions {
    fn default() -> Self {
        Self { emoji: true }
    }
}

pub fn init_logger(
    debug_logs: bool,
    log_dir: Option<&str>,
    logger_type: &LoggerType,
) -> Result<(MultiProgress, ReconfigurationHandle), FlexiLoggerError> {
    init_logger_with_options(debug_logs, log_dir, logger_type, OutputOptions::default())
}

pub fn init_logger_with_options(
    debug_logs: bool,
    log_dir: Option<&str>,
    logger_type: &LoggerType,
    options: OutputOptions,
) -> Result<(MultiProgress, ReconfigurationHandle), FlexiLoggerError> {
    let logger_formatter = if options.emoji {
        formatter_for::<true>(logger_type)
    } else {
        formatter_for::<false>(logger_type)
    };

    let (logger, handle) = if let Some(log_dir) = log_dir {
        let mut logger = Logger::with_env_or_str("debug")
            .log_to_file()
            .format_for_stderr(logger_formatter)
            .set_palette("196;208;51;7;8".to_string())
            .directory(log_dir)
            .duplicate_to_stderr(match debug_logs {
                true => Duplicate::Debug,
                false => Duplicate::Info,
            })
            .print_message();

        match logger_type {
            LoggerType::Activate => logger = logger.discriminant("activate"),
            LoggerType::Wait => logger = logger.discriminant("wait"),
            LoggerType::Revoke => logger = logger.discriminant("revoke"),
            LoggerType::Deploy => (),
        }

        logger.build()?
    } else {
        Logger::with_env_or_str(match debug_logs {
            true => "debug",
            false => "info",
        })
        .log_target(LogTarget::StdErr)
        .format(logger_formatter)
        .set_palette("196;208;51;7;8".to_string())
        .build()?
    };

    let multi = MultiProgress::new();
    LogWrapper::new(multi.clone(), logger).try_init().unwrap();

    Ok((multi, handle))
}

pub mod cli;
pub mod command;
pub mod data;
pub mod deploy;
pub mod push;

#[derive(Debug, Clone)]
pub struct CmdOverrides {
    pub ssh_user: Option<String>,
    pub profile_user: Option<String>,
    pub ssh_opts: Option<String>,
    pub groups: Option<Vec<String>>,
    pub fast_connection: Option<bool>,
    pub auto_rollback: Option<bool>,
    pub hostname: Option<String>,
    pub magic_rollback: Option<bool>,
    pub temp_path: Option<PathBuf>,
    pub confirm_timeout: Option<u16>,
    pub activation_timeout: Option<u16>,
    pub sudo: Option<String>,
    pub interactive_sudo: Option<bool>,
    pub dry_activate: bool,
    pub remote_build: bool,
}

#[derive(PartialEq, Debug)]
pub struct DeployFlake<'a> {
    pub repo: &'a str,
    pub node: Option<String>,
    pub profile: Option<String>,
}

#[derive(Error, Debug)]
pub enum ParseFlakeError {
    #[error("The given path was too long, did you mean to put something in quotes?")]
    PathTooLong,
    #[error("Unrecognized node or token encountered")]
    Unrecognized,
}

/// The text between the quotes of a string node
fn string_content(string: &rnix::SyntaxNode) -> Result<String, ParseFlakeError> {
    Ok(string
        .children_with_tokens()
        .nth(1)
        .ok_or(ParseFlakeError::Unrecognized)?
        .into_token()
        .ok_or(ParseFlakeError::Unrecognized)?
        .text()
        .to_string())
}

fn parse_fragment(fragment: &str) -> Result<(Option<String>, Option<String>), ParseFlakeError> {
    let mut node: Option<String> = None;
    let mut profile: Option<String> = None;

    let ast = rnix::parse(fragment);

    let first_child = match ast.root().node().first_child() {
        Some(x) => x,
        None => return Ok((None, None)),
    };

    // A quoted node name without a profile, e.g. `"example.com"`
    if first_child.kind() == NODE_STRING {
        return Ok((Some(string_content(&first_child)?), None));
    }

    let mut node_over = false;

    for entry in first_child.children_with_tokens() {
        let x: Option<String> = match (entry.kind(), node_over) {
            (TOKEN_DOT, false) => {
                node_over = true;
                None
            }
            (TOKEN_DOT, true) => {
                return Err(ParseFlakeError::PathTooLong);
            }
            (NODE_IDENT, _) => Some(
                entry
                    .into_node()
                    .ok_or(ParseFlakeError::Unrecognized)?
                    .text()
                    .to_string(),
            ),
            (TOKEN_IDENT | TOKEN_INTEGER, _) => Some(
                entry
                    .into_token()
                    .ok_or(ParseFlakeError::Unrecognized)?
                    .text()
                    .to_string(),
            ),
            (NODE_STRING, _) => Some(string_content(
                &entry.into_node().ok_or(ParseFlakeError::Unrecognized)?,
            )?),
            _ => return Err(ParseFlakeError::Unrecognized),
        };

        if !node_over {
            node = x;
        } else {
            profile = x;
        }
    }

    Ok((node, profile))
}

pub fn parse_flake(flake: &str) -> Result<DeployFlake<'_>, ParseFlakeError> {
    let flake_fragment_start = flake.find('#');
    let (repo, maybe_fragment) = match flake_fragment_start {
        Some(s) => (&flake[..s], Some(&flake[s + 1..])),
        None => (flake, None),
    };

    let mut node: Option<String> = None;
    let mut profile: Option<String> = None;

    if let Some(fragment) = maybe_fragment {
        (node, profile) = parse_fragment(fragment)?;
    }

    Ok(DeployFlake {
        repo,
        node,
        profile,
    })
}

#[test]
fn test_parse_flake() {
    assert_eq!(
        parse_flake("../deploy/examples/system").unwrap(),
        DeployFlake {
            repo: "../deploy/examples/system",
            node: None,
            profile: None,
        }
    );

    assert_eq!(
        parse_flake("../deploy/examples/system#").unwrap(),
        DeployFlake {
            repo: "../deploy/examples/system",
            node: None,
            profile: None,
        }
    );

    assert_eq!(
        parse_flake("../deploy/examples/system#computer.\"something.nix\"").unwrap(),
        DeployFlake {
            repo: "../deploy/examples/system",
            node: Some("computer".to_string()),
            profile: Some("something.nix".to_string()),
        }
    );

    assert_eq!(
        parse_flake("../deploy/examples/system#\"example.com\".system").unwrap(),
        DeployFlake {
            repo: "../deploy/examples/system",
            node: Some("example.com".to_string()),
            profile: Some("system".to_string()),
        }
    );

    assert_eq!(
        parse_flake("../deploy/examples/system#\"example.com\"").unwrap(),
        DeployFlake {
            repo: "../deploy/examples/system",
            node: Some("example.com".to_string()),
            profile: None,
        }
    );

    assert_eq!(
        parse_flake("../deploy/examples/system#\"42\"").unwrap(),
        DeployFlake {
            repo: "../deploy/examples/system",
            node: Some("42".to_string()),
            profile: None,
        }
    );

    assert_eq!(
        parse_flake("../deploy/examples/system#42").unwrap(),
        DeployFlake {
            repo: "../deploy/examples/system",
            node: Some("42".to_string()),
            profile: None,
        }
    );

    assert_eq!(
        parse_flake("../deploy/examples/system#example").unwrap(),
        DeployFlake {
            repo: "../deploy/examples/system",
            node: Some("example".to_string()),
            profile: None
        }
    );

    assert_eq!(
        parse_flake("../deploy/examples/system#example.system").unwrap(),
        DeployFlake {
            repo: "../deploy/examples/system",
            node: Some("example".to_string()),
            profile: Some("system".to_string())
        }
    );

    assert_eq!(
        parse_flake("../deploy/examples/system").unwrap(),
        DeployFlake {
            repo: "../deploy/examples/system",
            node: None,
            profile: None,
        }
    );
}

pub fn parse_file<'a>(
    file: &'a str,
    attribute: &'a str,
) -> Result<DeployFlake<'a>, ParseFlakeError> {
    let (node, profile) = parse_fragment(attribute)?;

    Ok(DeployFlake {
        repo: file,
        node,
        profile,
    })
}

#[derive(Debug, Clone)]
pub struct DeployData {
    pub node_name: String,
    pub node: data::Node,
    pub profile_name: String,
    pub profile: data::Profile,

    pub cmd_overrides: CmdOverrides,

    pub merged_settings: data::GenericSettings,

    pub debug_logs: bool,
    pub log_dir: Option<String>,

    pub progressbar: Option<indicatif::ProgressBar>,
}

#[derive(Debug, Clone)]
pub struct DeployDefs {
    pub ssh_user: Option<String>,
    pub profile_user: String,
    pub sudo: Option<String>,
    pub sudo_password: Option<String>,
}
enum ProfileInfo {
    ProfilePath {
        profile_path: String,
    },
    ProfileUserAndName {
        profile_user: String,
        profile_name: String,
    },
}

#[derive(Error, Debug)]
pub enum DeployDataDefsError {
    #[error("Neither `user` nor `sshUser` are set for profile {0} of node {1}")]
    NoProfileUser(String, String),
}

impl DeployData {
    pub fn defs(&self) -> Result<DeployDefs, DeployDataDefsError> {
        let ssh_user = self.merged_settings.ssh_user.clone();

        let profile_user = self.get_profile_user()?;

        let sudo: Option<String> = match self.merged_settings.user {
            Some(ref user) if self.login_user().as_ref() != Some(user) => {
                Some(format!("{} {}", self.get_sudo(), user))
            }
            _ => None,
        };

        Ok(DeployDefs {
            ssh_user,
            profile_user,
            sudo,
            sudo_password: None,
        })
    }

    /// The user that SSH logs in as. Without `sshUser`, `ssh -G` resolves it from
    /// the SSH config, falling back to the local username. `None` if that fails.
    fn login_user(&self) -> Option<String> {
        if let Some(ref ssh_user) = self.merged_settings.ssh_user {
            return Some(ssh_user.clone());
        }

        let hostname = match self.cmd_overrides.hostname {
            Some(ref x) => x,
            None => &self.node.node_settings.hostname,
        };

        let login_user = std::process::Command::new("ssh")
            .arg("-G")
            .args(&self.merged_settings.ssh_opts)
            .arg(hostname)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .and_then(|stdout| {
                stdout
                    .lines()
                    .find_map(|line| line.strip_prefix("user ").map(str::to_owned))
            });

        if login_user.is_none() {
            log::warn!(
                "Could not get the SSH login user for {} from `ssh -G`, so activation will use sudo. Set `sshUser` to avoid this.",
                hostname
            );
        }

        login_user
    }

    fn get_profile_user(&self) -> Result<String, DeployDataDefsError> {
        let profile_user = match self.merged_settings.user {
            Some(ref x) => x.clone(),
            None => match self.merged_settings.ssh_user {
                Some(ref x) => x.clone(),
                None => {
                    return Err(DeployDataDefsError::NoProfileUser(
                        self.profile_name.to_owned(),
                        self.node_name.to_owned(),
                    ))
                }
            },
        };
        Ok(profile_user)
    }

    fn get_sudo(&self) -> String {
        match self.merged_settings.sudo {
            Some(ref x) => x.clone(),
            None => "sudo -u".to_string(),
        }
    }

    fn get_profile_info(&self) -> Result<ProfileInfo, DeployDataDefsError> {
        match self.profile.profile_settings.profile_path {
            Some(ref profile_path) => Ok(ProfileInfo::ProfilePath {
                profile_path: profile_path.to_string(),
            }),
            None => {
                let profile_user = self.get_profile_user()?;
                Ok(ProfileInfo::ProfileUserAndName {
                    profile_user,
                    profile_name: self.profile_name.to_string(),
                })
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn make_deploy_data(
    top_settings: &data::GenericSettings,
    node: &data::Node,
    node_name: String,
    profile: &data::Profile,
    profile_name: String,
    cmd_overrides: &CmdOverrides,
    debug_logs: bool,
    log_dir: Option<String>,
) -> DeployData {
    let mut merged_settings = profile.generic_settings.clone();
    merged_settings.merge(node.generic_settings.clone());
    merged_settings.merge(top_settings.clone());

    // build all machines remotely when the command line flag is set
    if cmd_overrides.remote_build {
        merged_settings.remote_build = Some(cmd_overrides.remote_build);
    }
    if cmd_overrides.ssh_user.is_some() {
        merged_settings.ssh_user = cmd_overrides.ssh_user.clone();
    }
    if cmd_overrides.profile_user.is_some() {
        merged_settings.user = cmd_overrides.profile_user.clone();
    }
    if let Some(ref ssh_opts) = cmd_overrides.ssh_opts {
        merged_settings.ssh_opts = parse_ssh_opts(ssh_opts);
    }
    if let Some(fast_connection) = cmd_overrides.fast_connection {
        merged_settings.fast_connection = Some(fast_connection);
    }
    if let Some(auto_rollback) = cmd_overrides.auto_rollback {
        merged_settings.auto_rollback = Some(auto_rollback);
    }
    if let Some(magic_rollback) = cmd_overrides.magic_rollback {
        merged_settings.magic_rollback = Some(magic_rollback);
    }
    if let Some(confirm_timeout) = cmd_overrides.confirm_timeout {
        merged_settings.confirm_timeout = Some(confirm_timeout);
    }
    if let Some(activation_timeout) = cmd_overrides.activation_timeout {
        merged_settings.activation_timeout = Some(activation_timeout);
    }
    if let Some(interactive_sudo) = cmd_overrides.interactive_sudo {
        merged_settings.interactive_sudo = Some(interactive_sudo);
    }

    DeployData {
        node_name,
        node: node.clone(),
        profile_name,
        profile: profile.clone(),
        cmd_overrides: cmd_overrides.clone(),
        merged_settings,
        debug_logs,
        log_dir,
        progressbar: None,
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn parse_ssh_opts_keeps_quoted_proxycommand_as_one_token() {
        // Regression test for #130.
        let ssh_opts = r#"-o ProxyCommand="wstunnel -L stdio:%h:%p wss://wstunnel.example.com""#;
        assert_eq!(
            parse_ssh_opts(ssh_opts),
            vec![
                "-o",
                "ProxyCommand=wstunnel -L stdio:%h:%p wss://wstunnel.example.com",
            ]
        );
    }

    #[test]
    fn parse_ssh_opts_falls_back_to_space_split_on_bad_quoting() {
        let ssh_opts = r#"-o ProxyCommand="unterminated"#;
        assert_eq!(
            parse_ssh_opts(ssh_opts),
            vec!["-o", "ProxyCommand=\"unterminated"]
        );
    }
}
