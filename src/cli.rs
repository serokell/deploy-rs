// SPDX-FileCopyrightText: 2020 Serokell <https://serokell.io/>
// SPDX-FileCopyrightText: 2021 Yannik Sander <contact@ysndr.de>
//
// SPDX-License-Identifier: MPL-2.0

use std::collections::HashMap;
use std::io::{stdin, stdout, IsTerminal, Write};
use std::time::Duration;

use clap::{ArgMatches, FromArgMatches, Parser};
use indicatif::{MultiProgress, ProgressBar, ProgressState, ProgressStyle};
use tokio::join;

use crate as deploy;
use crate::command;

use self::deploy::{DeployFlake, ParseFlakeError};
use futures_util::stream::{StreamExt, TryStreamExt};
use log::{debug, error, info, warn};
use serde::Serialize;
use std::path::PathBuf;
use std::process::Stdio;
use thiserror::Error;
use tokio::process::Command;
use tokio::task::JoinSet;

/// Simple Rust rewrite of a simple Nix Flake deployment tool
#[derive(Parser, Debug, Clone)]
#[command(version, author = "Serokell <https://serokell.io/>")]
pub struct Opts {
    /// The flake to deploy
    #[arg(group = "deploy")]
    target: Option<String>,

    /// A list of flakes to deploy alternatively
    #[arg(long, group = "deploy", num_args = 1..)]
    targets: Option<Vec<String>>,
    /// Treat targets as files instead of flakes
    #[clap(short, long)]
    file: Option<String>,
    /// Check signatures when using `nix copy`
    #[arg(short, long)]
    checksigs: bool,
    /// Use the interactive prompt before deployment
    #[arg(short, long)]
    interactive: bool,
    /// Extra arguments to be passed to nix build
    #[arg(last = true)]
    extra_build_args: Vec<String>,

    /// Print debug logs to output
    #[arg(short, long)]
    debug_logs: bool,
    /// Directory to print logs to (including the background activation process)
    #[arg(long)]
    log_dir: Option<String>,
    /// Disable the progress bars shown for concurrent builds (multiple remote
    /// hosts) on a terminal, letting nix write its output directly — e.g. to
    /// pipe deploy into nix-output-monitor or capture clean CI logs.
    #[arg(long)]
    no_progress: bool,
    /// Disable prefixing lines coming from the remote server with a marker
    /// (📠, or `[remote]` with --no-emoji).
    /// Use this if a script or another tool parses deploy's output and the
    /// prefix would interfere with it.
    #[arg(long)]
    no_demarcate_output: bool,
    /// Disable emoji in log output, progress bars, and the remote output prefix.
    /// The target's `activate-rs` must be from a deploy-rs version that knows
    /// this flag.
    #[arg(long)]
    no_emoji: bool,

    /// Keep the build outputs of each built profile
    #[arg(short, long)]
    keep_result: bool,
    /// Location to keep outputs from built profiles in
    #[arg(short, long)]
    result_path: Option<String>,

    /// Skip the automatic pre-build checks
    #[arg(short, long)]
    skip_checks: bool,

    /// Build on remote host
    #[arg(long)]
    remote_build: bool,

    /// Evaluate and build profiles on the target (use --remote-eval=false to disable)
    #[arg(long, require_equals = true, num_args = 0..=1, default_missing_value = "true")]
    remote_eval: Option<bool>,

    /// Override the SSH user with the given value
    #[arg(long)]
    ssh_user: Option<String>,
    /// Override the profile user with the given value
    #[arg(long)]
    profile_user: Option<String>,
    /// Override the SSH options used
    #[arg(long, allow_hyphen_values = true)]
    ssh_opts: Option<String>,
    /// Filter profiles by group (merged from profile/node/deploy)
    #[arg(long, num_args = 1..)]
    groups: Option<Vec<String>>,
    /// Override if the connecting to the target node should be considered fast
    #[arg(long)]
    fast_connection: Option<bool>,
    /// Override if a rollback should be attempted if activation fails
    #[arg(long)]
    auto_rollback: Option<bool>,
    /// Override hostname used for the node
    #[arg(long)]
    hostname: Option<String>,
    /// Make activation wait for confirmation, or roll back after a period of time
    #[arg(long)]
    magic_rollback: Option<bool>,
    /// How long activation should wait for confirmation (if using magic-rollback)
    #[arg(long)]
    confirm_timeout: Option<u16>,
    /// How long we should wait for profile activation
    #[arg(long)]
    activation_timeout: Option<u16>,
    /// Where to store temporary files (only used by magic-rollback)
    #[arg(long)]
    temp_path: Option<PathBuf>,
    /// Show what will be activated on the machines
    #[arg(long, conflicts_with_all = ["test", "boot"])]
    dry_activate: bool,
    /// Don't activate, but update the boot loader to boot into the new profile
    #[arg(long, conflicts_with_all = ["test", "dry_activate"])]
    boot: bool,
    /// Activate the configuration, but don't update the boot loader
    #[arg(long, conflicts_with_all = ["boot", "dry_activate"])]
    test: bool,
    /// Revoke all previously succeeded deploys when deploying multiple profiles
    #[arg(long)]
    rollback_succeeded: Option<bool>,
    /// Which sudo command to use. Must accept at least two arguments: user name to execute commands as and the rest is the command to execute
    #[arg(long)]
    sudo: Option<String>,
    /// Prompt for sudo password during activation.
    #[arg(long)]
    interactive_sudo: Option<bool>,
}

/// Returns if the available Nix installation supports flakes
async fn test_flake_support() -> Result<bool, std::io::Error> {
    debug!("Checking for flake support");

    Ok(Command::new("nix")
        .arg("eval")
        .arg("--expr")
        .arg("builtins.getFlake")
        // This will error on some machines "intentionally", and we don't really need that printing
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await?
        .success())
}

#[derive(Error, Debug)]
pub enum NixCheckError {}

impl command::HasCommandError for NixCheckError {
    fn title() -> String {
        "Nix checking".to_string()
    }
}

#[derive(Error, Debug)]
pub enum CheckDeploymentError {
    #[error("{0}")]
    NixCheck(#[from] command::CommandError<NixCheckError>),
}

async fn check_deployment(
    supports_flakes: bool,
    repo: &str,
    extra_build_args: &[String],
) -> Result<(), CheckDeploymentError> {
    info!("Running checks for flake in {}", repo);

    let mut check_command = match supports_flakes {
        true => Command::new("nix"),
        false => Command::new("nix-build"),
    };

    if supports_flakes {
        check_command.arg("flake").arg("check").arg(repo);
    } else {
        check_command.arg("-E")
                .arg("--no-out-link")
                .arg(format!("let r = import {}/.; x = (if builtins.isFunction r then (r {{}}) else r); in if x ? checks then x.checks.${{builtins.currentSystem}} else {{}}", repo));
    }

    check_command.args(extra_build_args);

    command::Command::new(check_command)
        .status()
        .await
        .map_err(CheckDeploymentError::NixCheck)?;

    Ok(())
}

#[derive(Error, Debug)]
pub enum NixEvalError {}

impl command::HasCommandError for NixEvalError {
    fn title() -> String {
        "Nix eval".to_string()
    }
}

#[derive(Error, Debug)]
pub enum GetDeploymentDataError {
    #[error("{0}")]
    NixEval(#[from] command::CommandError<NixEvalError>),
    #[error("Error converting evaluation output to utf8: {0}")]
    DecodeUtf8(#[from] std::string::FromUtf8Error),
    #[error("Error decoding the JSON from evaluation: {0}")]
    DecodeJson(#[from] serde_json::error::Error),
    #[error("Impossible happened: profile is set but node is not")]
    ProfileNoNode,
}

pub(crate) fn nix_string(value: &str) -> String {
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace("${", "\\${")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\t', "\\t")
    )
}

/// Node/profile names used in the remote-eval flake installable must be
/// shell- and Nix-safe attribute names. Dots are allowed so FQDN node names
/// such as `example.com` work; `.` and `..` are rejected.
pub(crate) fn remote_eval_selector_is_valid(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// Evaluates the Nix in the given `repo` and return the processed Data from it
async fn get_deployment_data(
    supports_flakes: bool,
    flakes: &[deploy::DeployFlake<'_>],
    remote_eval: Option<bool>,
    extra_build_args: &[String],
) -> Result<Vec<deploy::data::Data>, GetDeploymentDataError> {
    futures_util::stream::iter(flakes).then(|flake| async move {

    info!("Evaluating flake in {}", flake.repo);

    let mut eval_command = if supports_flakes {
        Command::new("nix")
    } else {
        Command::new("nix-instantiate")
    };

    let override_value = match remote_eval {
        Some(true) => "true",
        Some(false) => "false",
        None => "null",
    };
    let patch_deploy = format!(
        "({}) {override_value}",
        include_str!("../nix/transform-deploy.nix")
    );

    if supports_flakes {
        // Always use the native flake installable so evaluation keeps
        // eval-cache and stays unaffected by `trust-tarballs-from-git-forges`
        // settings that only apply to `builtins.getFlake`.
        eval_command
            .arg("eval")
            .arg("--json")
            .arg(format!("{}#deploy", flake.repo));

        let selection = match (&flake.node, &flake.profile) {
            (Some(node), Some(profile)) => format!(
                r#"let node = {node}; profile = {profile}; n = deploy.nodes.${{node}}; in
                   deploy // {{ nodes = {{ ${{node}} = n // {{
                     profiles = {{ ${{profile}} = n.profiles.${{profile}}; }};
                   }}; }}; }}"#,
                node = nix_string(node),
                profile = nix_string(profile),
            ),
            (Some(node), None) => format!(
                r#"let node = {}; in deploy // {{ nodes = {{ ${{node}} = deploy.nodes.${{node}}; }}; }}"#,
                nix_string(node),
            ),
            (None, None) => "deploy".into(),
            (None, Some(_)) => return Err(GetDeploymentDataError::ProfileNoNode),
        };
        eval_command.arg("--apply").arg(format!("deploy: ({patch_deploy}) ({selection})"));
    } else {
        eval_command
            .args(["--strict", "--read-write-mode", "--json", "--eval", "-E"])
            .arg(format!(
                "({patch_deploy}) (let r = import {}/.; in if builtins.isFunction r then (r {{}}).deploy else r.deploy)",
                flake.repo
            ));
    };

    eval_command.args(extra_build_args).stdout(Stdio::piped());

    let build_child = eval_command
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|err| GetDeploymentDataError::NixEval(command::CommandError::RunError(err)))?;

    let build_output = build_child
        .wait_with_output()
        .await
        .map_err(|err| GetDeploymentDataError::NixEval(command::CommandError::RunError(err)))?;

    match build_output.status.code() {
        Some(0) => (),
        _exit_code => {
            return Err(GetDeploymentDataError::NixEval(
                command::CommandError::Exit(build_output, format!("{:?}", eval_command)),
            ))
        }
    }

    let data_json = String::from_utf8(build_output.stdout)?;

    Ok(serde_json::from_str(&data_json)?)
}).try_collect().await
}

#[derive(Serialize)]
struct PromptPart<'a> {
    user: &'a str,
    ssh_user: &'a Option<String>,
    path: String,
    hostname: &'a str,
    ssh_opts: &'a [String],
}

fn print_deployment(
    parts: &[(
        &deploy::DeployFlake<'_>,
        deploy::DeployData,
        deploy::DeployDefs,
    )],
) -> Result<(), toml::ser::Error> {
    let mut part_map: HashMap<String, HashMap<String, PromptPart>> = HashMap::new();

    for (flake, data, defs) in parts {
        let settings = &data.profile.profile_settings;
        let displayed_path = match settings.path.as_deref() {
            Some(path) if path.starts_with("/nix/store/") => path.to_owned(),
            Some(path) => settings.drv_path.as_deref().unwrap_or(path).to_owned(),
            None => format!(
                "{}#deploy.nodes.{}.profiles.{}.path (remote eval)",
                flake.repo,
                nix_string(&data.node_name),
                nix_string(&data.profile_name),
            ),
        };
        part_map
            .entry(data.node_name.to_string())
            .or_default()
            .insert(
                data.profile_name.to_string(),
                PromptPart {
                    user: &defs.profile_user,
                    ssh_user: &defs.ssh_user,
                    path: displayed_path,
                    hostname: &data.node.node_settings.hostname,
                    ssh_opts: &data.merged_settings.ssh_opts,
                },
            );
    }

    let toml = toml::to_string(&part_map)?;

    info!("The following profiles are going to be deployed:\n{}", toml);

    Ok(())
}
#[derive(Error, Debug)]
pub enum PromptDeploymentError {
    #[error("Failed to make printable TOML of deployment: {0}")]
    TomlFormat(#[from] toml::ser::Error),
    #[error("Failed to flush stdout prior to query: {0}")]
    StdoutFlush(std::io::Error),
    #[error("Failed to read line from stdin: {0}")]
    StdinRead(std::io::Error),
    #[error("User cancelled deployment")]
    Cancelled,
}

fn prompt_deployment(
    parts: &[(
        &deploy::DeployFlake<'_>,
        deploy::DeployData,
        deploy::DeployDefs,
    )],
) -> Result<(), PromptDeploymentError> {
    print_deployment(parts)?;

    info!("Are you sure you want to deploy these profiles?");
    print!("> ");

    stdout()
        .flush()
        .map_err(PromptDeploymentError::StdoutFlush)?;

    let mut s = String::new();
    stdin()
        .read_line(&mut s)
        .map_err(PromptDeploymentError::StdinRead)?;

    if !yn::yes(&s) {
        if yn::is_somewhat_yes(&s) {
            info!(
                "Sounds like you might want to continue, to be more clear please just say \"yes\". Do you want to deploy these profiles?"
            );
            print!("> ");

            stdout()
                .flush()
                .map_err(PromptDeploymentError::StdoutFlush)?;

            let mut s = String::new();
            stdin()
                .read_line(&mut s)
                .map_err(PromptDeploymentError::StdinRead)?;

            if !yn::yes(&s) {
                return Err(PromptDeploymentError::Cancelled);
            }
        } else {
            if !yn::no(&s) {
                info!(
                    "That was unclear, but sounded like a no to me. Please say \"yes\" or \"no\" to be more clear."
                );
            }

            return Err(PromptDeploymentError::Cancelled);
        }
    }

    Ok(())
}

#[derive(Error, Debug)]
pub enum RunDeployError {
    #[error("Failed to deploy profile {0} to node {1}: {2}")]
    DeployProfile(String, String, deploy::deploy::DeployProfileError),
    #[error("Failed to build profile {0} on node {1}: {2}")]
    BuildProfile(String, String, deploy::push::PushProfileError),
    #[error("Failed to push profile {0} to node {1}: {2}")]
    PushProfile(String, String, deploy::push::PushProfileError),
    #[error("No profile named `{0}` was found")]
    ProfileNotFound(String),
    #[error("No node named `{0}` was found")]
    NodeNotFound(String),
    #[error("Profile was provided without a node name")]
    ProfileWithoutNode,
    #[error("Error processing deployment definitions: {0}")]
    DeployDataDefs(#[from] deploy::DeployDataDefsError),
    #[error("Failed to make printable TOML of deployment: {0}")]
    TomlFormat(#[from] toml::ser::Error),
    #[error("{0}")]
    PromptDeployment(#[from] PromptDeploymentError),
    #[error("Failed to revoke profile {0} for node {1}: {2}")]
    RevokeProfile(String, String, deploy::deploy::RevokeProfileError),
    #[error("Deployment to node {0} failed, rolled back to previous generation")]
    Rollback(String),
    #[error("Profile {0} on node {1} has no path")]
    MissingPath(String, String),
    #[error(
        "remoteEval requires a github:OWNER/REPO/COMMIT flake reference with a full commit SHA"
    )]
    UnpinnedRemoteEval,
    #[error("remoteEval does not support extra Nix arguments after --")]
    RemoteEvalExtraArgs,
    #[error("remoteEval does not support --keep-result or --result-path")]
    RemoteEvalResultLink,
    #[error(
        "remoteEval requires node and profile names made of letters, digits, hyphens, underscores, or dots (and not empty, `.`, or `..`)"
    )]
    RemoteEvalSelector,
}

type ToDeploy<'a> = Vec<(
    &'a deploy::DeployFlake<'a>,
    deploy::data::Data,
    (&'a str, &'a deploy::data::Node),
    (&'a str, &'a deploy::data::Profile),
)>;

// Index into parts and the realised closure for that deployment.
type BuiltProfile = (usize, String);
// Per-host build results from the async remote-build pipeline: one Vec of
// BuiltProfile per host (built in order), or an error if that host's build failed.
type RemoteBuildResults = Vec<Result<Vec<BuiltProfile>, RunDeployError>>;
// Per-profile build+push results from the async local-build pipeline.
type LocalBuildResults = Vec<Result<BuiltProfile, RunDeployError>>;

fn separator(_state: &ProgressState, w: &mut dyn std::fmt::Write) {
    let _ = write!(w, "│");
}

#[allow(clippy::too_many_arguments)]
async fn run_deploy(
    deploy_flakes: Vec<deploy::DeployFlake<'_>>,
    data: Vec<deploy::data::Data>,
    supports_flakes: bool,
    check_sigs: bool,
    interactive: bool,
    cmd_overrides: &deploy::CmdOverrides,
    keep_result: bool,
    result_path: Option<&str>,
    extra_build_args: &[String],
    debug_logs: bool,
    dry_activate: bool,
    boot: bool,
    test: bool,
    log_dir: &Option<String>,
    rollback_succeeded: bool,
    no_progress: bool,
    demarcate_output: bool,
    mp: MultiProgress,
    output_options: deploy::OutputOptions,
) -> Result<(), RunDeployError> {
    let to_deploy: ToDeploy = deploy_flakes
        .iter()
        .zip(&data)
        .map(|(deploy_flake, data)| {
            let to_deploys: ToDeploy = match (&deploy_flake.node, &deploy_flake.profile) {
                (Some(node_name), Some(profile_name)) => {
                    let node = match data.nodes.get(node_name) {
                        Some(x) => x,
                        None => return Err(RunDeployError::NodeNotFound(node_name.clone())),
                    };
                    let profile = match node.node_settings.profiles.get(profile_name) {
                        Some(x) => x,
                        None => return Err(RunDeployError::ProfileNotFound(profile_name.clone())),
                    };

                    vec![(
                        deploy_flake,
                        data.clone(),
                        (node_name.as_str(), node),
                        (profile_name.as_str(), profile),
                    )]
                }
                (Some(node_name), None) => {
                    let node = match data.nodes.get(node_name) {
                        Some(x) => x,
                        None => return Err(RunDeployError::NodeNotFound(node_name.clone())),
                    };

                    let mut profiles_list: Vec<(&str, &deploy::data::Profile)> = Vec::new();

                    for profile_name in [
                        node.node_settings.profiles_order.iter().collect(),
                        node.node_settings.profiles.keys().collect::<Vec<&String>>(),
                    ]
                    .concat()
                    {
                        let profile = match node.node_settings.profiles.get(profile_name) {
                            Some(x) => x,
                            None => {
                                return Err(RunDeployError::ProfileNotFound(profile_name.clone()));
                            }
                        };

                        if !profiles_list.iter().any(|(n, _)| n == profile_name) {
                            profiles_list.push((profile_name, profile));
                        }
                    }

                    profiles_list
                        .into_iter()
                        .map(|x| (deploy_flake, data.clone(), (node_name.as_str(), node), x))
                        .collect()
                }
                (None, None) => {
                    let mut l = Vec::new();

                    for (node_name, node) in &data.nodes {
                        let mut profiles_list: Vec<(&str, &deploy::data::Profile)> = Vec::new();

                        for profile_name in [
                            node.node_settings.profiles_order.iter().collect(),
                            node.node_settings.profiles.keys().collect::<Vec<&String>>(),
                        ]
                        .concat()
                        {
                            let profile = match node.node_settings.profiles.get(profile_name) {
                                Some(x) => x,
                                None => {
                                    return Err(RunDeployError::ProfileNotFound(
                                        profile_name.clone(),
                                    ));
                                }
                            };

                            if !profiles_list.iter().any(|(n, _)| n == profile_name) {
                                profiles_list.push((profile_name, profile));
                            }
                        }

                        let ll: ToDeploy = profiles_list
                            .into_iter()
                            .map(|x| (deploy_flake, data.clone(), (node_name.as_str(), node), x))
                            .collect();

                        l.extend(ll);
                    }

                    l
                }
                (None, Some(_)) => return Err(RunDeployError::ProfileWithoutNode),
            };
            Ok(to_deploys)
        })
        .collect::<Result<Vec<ToDeploy>, RunDeployError>>()?
        .into_iter()
        .flatten()
        .collect();

    let mut parts: Vec<(
        &deploy::DeployFlake<'_>,
        deploy::DeployData,
        deploy::DeployDefs,
    )> = Vec::new();

    for (deploy_flake, data, (node_name, node), (profile_name, profile)) in to_deploy {
        let deploy_data = deploy::make_deploy_data(
            &data.generic_settings,
            node,
            node_name.to_string(),
            profile,
            profile_name.to_string(),
            cmd_overrides,
            debug_logs,
            log_dir.clone(),
        );

        if let Some(ref groups) = cmd_overrides.groups {
            if !deploy_data
                .merged_settings
                .groups
                .iter()
                .any(|g| groups.contains(g))
            {
                continue;
            }
        }

        if deploy_data.merged_settings.remote_eval == Some(true) {
            if !supports_flakes || !deploy::push::is_pinned_github_flake(deploy_flake.repo) {
                return Err(RunDeployError::UnpinnedRemoteEval);
            }
            if ![node_name, profile_name]
                .iter()
                .all(|name| remote_eval_selector_is_valid(name))
            {
                return Err(RunDeployError::RemoteEvalSelector);
            }
            if !extra_build_args.is_empty() {
                return Err(RunDeployError::RemoteEvalExtraArgs);
            }
            if keep_result || result_path.is_some() {
                return Err(RunDeployError::RemoteEvalResultLink);
            }
        } else if profile.profile_settings.path.is_none() {
            return Err(RunDeployError::MissingPath(
                profile_name.to_owned(),
                node_name.to_owned(),
            ));
        }

        let mut deploy_defs = deploy_data.defs()?;

        if deploy_data
            .merged_settings
            .interactive_sudo
            .unwrap_or(false)
        {
            warn!(
                "Interactive sudo is enabled! Using a sudo password is less secure than correctly configured SSH keys.\nPlease use keys in production environments."
            );

            if deploy_data.merged_settings.sudo.is_some() {
                warn!(
                    "Custom sudo commands should be configured to accept password input from stdin when using the 'interactive sudo' option. Deployment may fail if the custom command ignores stdin."
                );
            } else {
                // this configures sudo to hide the password prompt and accept input from stdin
                // at the time of writing, deploy_defs.sudo defaults to 'sudo -u root' when using user=root and sshUser as non-root
                let original = deploy_defs.sudo.unwrap_or("sudo".to_string());
                deploy_defs.sudo = Some(format!("{} -S -p \"\"", original));
            }

            info!(
                "You will now be prompted for the sudo password for {}.",
                node.node_settings.hostname
            );
            let sudo_password = rpassword::prompt_password(format!(
                "(sudo for {}) Password: ",
                node.node_settings.hostname
            ))
            .unwrap_or("".to_string());

            deploy_defs.sudo_password = Some(sudo_password);
        }

        if deploy_data.merged_settings.remote_eval == Some(true) && deploy_defs.sudo.is_some() {
            warn!(
                "remoteEval with sudo: the store path returned by sshUser `{}` on node `{}` will be executed via sudo as `{}`. Only use an sshUser you trust to return a genuine profile path.",
                deploy_defs.ssh_user.as_deref().unwrap_or("<from SSH configuration>"),
                deploy_data.node_name, deploy_defs.profile_user,
            );
        }

        parts.push((deploy_flake, deploy_data, deploy_defs));
    }

    if parts.is_empty() {
        info!("No profiles matched selection.");
        return Ok(());
    }

    if interactive {
        prompt_deployment(&parts[..])?;
    } else {
        print_deployment(&parts[..])?;
    }

    let mut build_data: Vec<_> = parts
        .iter()
        .enumerate()
        .map(|(index, (deploy_flake, deploy_data, deploy_defs))| {
            (
                index,
                deploy::push::PushProfileData {
                    supports_flakes,
                    check_sigs,
                    repo: deploy_flake.repo.to_string(),
                    deploy_data: deploy_data.clone(),
                    deploy_defs: deploy_defs.clone(),
                    keep_result,
                    result_path: result_path.map(str::to_string),
                    extra_build_args: extra_build_args.to_vec(),
                    remote_root: None,
                },
            )
        })
        .collect();

    // Track reservations outside the build tasks so partial successes and build
    // errors cannot drop the information needed to release their roots.
    let mut retained_roots = Vec::new();
    let result = async {
        for (_, data) in &mut build_data {
            if data.deploy_data.merged_settings.remote_eval == Some(true) {
                data.remote_root = Some(
                    deploy::push::RemoteEvalRoot::reserve(data)
                        .await
                        .map_err(|err| {
                            RunDeployError::BuildProfile(
                                data.deploy_data.profile_name.clone(),
                                data.deploy_data.node_name.clone(),
                                err,
                            )
                        })?,
                );
            }
        }
        build_and_activate(
            &parts,
            &build_data,
            &mut retained_roots,
            dry_activate,
            boot,
            test,
            rollback_succeeded && cmd_overrides.auto_rollback.unwrap_or(true),
            no_progress,
            demarcate_output,
            output_options,
            mp,
        )
        .await
    }
    .await;

    for (index, data) in &build_data {
        if let Some(root) = &data.remote_root {
            if retained_roots.contains(index) {
                warn!(
                    "Retaining remote evaluation GC root {} on node {} because SSH did not confirm the remote command exited",
                    root.directory(), data.deploy_data.node_name,
                );
            } else if let Err(err) = root.release(data).await {
                warn!(
                    "Failed to release remote evaluation GC root {} on node {}: {}",
                    root.directory(),
                    data.deploy_data.node_name,
                    err,
                );
            }
        }
    }

    result
}

#[allow(clippy::too_many_arguments)]
async fn build_and_activate(
    parts: &[(
        &deploy::DeployFlake<'_>,
        deploy::DeployData,
        deploy::DeployDefs,
    )],
    build_data: &[(usize, deploy::push::PushProfileData)],
    retained_roots: &mut Vec<usize>,
    dry_activate: bool,
    boot: bool,
    test: bool,
    rollback_succeeded: bool,
    no_progress: bool,
    demarcate_output: bool,
    output_options: deploy::OutputOptions,
    mp: MultiProgress,
) -> Result<(), RunDeployError> {
    let (remote_builds, local_builds): (Vec<_>, Vec<_>) =
        build_data.iter().cloned().partition(|(_, data)| {
            data.deploy_data
                .merged_settings
                .remote_build
                .unwrap_or_default()
        });

    // the grouping by host will retain each hosts ordering by profiles_order since the fold is synchronous
    let remote_build_map: HashMap<_, Vec<_>> =
        remote_builds
            .into_iter()
            .fold(HashMap::new(), |mut accum, elem| {
                match accum.get_mut(&elem.1.deploy_data.node_name) {
                    Some(v) => {
                        v.push(elem);
                        accum
                    }
                    None => {
                        accum.insert(elem.1.deploy_data.node_name.clone(), vec![elem]);
                        accum
                    }
                }
            });

    // Show a progress bar only when building on more than one remote host at once
    // (concurrent output), writing to a real terminal, and not disabled via
    // --no-progress. Otherwise — a local build, a single remote host, output piped
    // to a file/CI/nix-output-monitor, or the flag — nix writes its native output
    // (native `-L`, errors, progress, or forwarded `internal-json`) directly.
    let use_progress =
        !no_progress && remote_build_map.len() > 1 && std::io::stderr().is_terminal();

    // show progress information
    let remote_mp = mp.clone();
    let spinner_style = ProgressStyle::with_template("{spinner:.blue} {prefix} {sep:.blue} {msg}")
        .expect("invalid template")
        .with_key("sep", separator)
        .tick_strings(&["⢎ ", "⠎⠁", "⠊⠑", "⠈⠱", " ⡱", "⢀⡰", "⢄⡠", "⢆⡀"]);
    let (finish_icon, finish_icon_error) = if output_options.emoji {
        ("✅", "❌")
    } else {
        ("[done]", "[failed]")
    };
    let finish_style = move || {
        ProgressStyle::with_template(&format!("{finish_icon} {{prefix}} {{sep:.blue}} {{msg}}"))
            .expect("invalid template")
            .with_key("sep", separator)
    };
    let finish_style_error = move || {
        ProgressStyle::with_template(&format!(
            "{finish_icon_error} {{prefix}} {{sep:.blue}} {{msg}}"
        ))
        .expect("invalid template")
        .with_key("sep", separator)
    };
    let new_spinner = || ProgressBar::new_spinner().with_style(spinner_style.clone());

    // Build (and, for local profiles, push) phase. Each profile's build yields
    // its realised /nix/store/... path, which every subsequent step needs:
    // push, activate, confirm, and revoke. The async pipeline below reorders
    // and regroups profiles by host, so closures are keyed by deployment index.
    let (remote_results, local_results): (RemoteBuildResults, LocalBuildResults) = join!(
        // remote builds can be run asynchronously
        async move {
            let mut set = JoinSet::new();

            #[allow(clippy::iter_kv_map)]
            for (_, profiles) in remote_build_map {
                // spawn one future for each host
                let pb = if use_progress {
                    let pb = remote_mp.add(new_spinner());
                    pb.enable_steady_tick(Duration::from_millis(80));
                    Some(pb)
                } else {
                    None
                };

                set.spawn(async move {
                    let mut built = Vec::new();
                    let mut result = Ok(());

                    // build profile in order, one after the other
                    for (index, mut profile) in profiles {
                        let nodename = profile.deploy_data.node_name.clone();
                        let profilename = profile.deploy_data.profile_name.clone();
                        if let Some(pb) = &pb {
                            pb.set_prefix(format!(
                                "Building profile '{}' on host '{}'",
                                profilename, nodename
                            ));
                            pb.set_message("...");
                            profile.deploy_data.progressbar = Some(pb.clone());
                        }

                        info!(
                            "starting build of profile {} on node {}",
                            profilename, nodename
                        );

                        match deploy::push::build_profile(&profile).await {
                            Ok(closure) => built.push((index, closure)),
                            Err(e) => {
                                result =
                                    Err(RunDeployError::BuildProfile(profilename, nodename, e));
                                break;
                            }
                        }
                    }

                    if let Some(pb) = &pb {
                        match &result {
                            Ok(()) => {
                                pb.set_style(finish_style());
                                pb.finish_with_message("Done!");
                            }
                            Err(e) => {
                                pb.set_style(finish_style_error());
                                pb.finish_with_message(format!("Error: {}", e));
                            }
                        }
                    }

                    result.map(|()| built)
                });
            }

            set.join_all().await
        },
        // run local builds synchronously to prevent hardware deadlocks
        async move {
            let mut set = JoinSet::new();

            for (index, mut data) in local_builds {
                let node_name = data.deploy_data.node_name.to_string();
                let profile_name = data.deploy_data.profile_name.to_string();

                // Only render a spinner when we have to coordinate with the
                // concurrent remote builds; otherwise let nix output natively.
                let pb = if use_progress {
                    let pb = mp.add(new_spinner());
                    pb.enable_steady_tick(Duration::from_millis(80));
                    pb.set_prefix(format!(
                        "Building profile '{}' for host '{}'",
                        profile_name, node_name
                    ));
                    pb.set_message("...");
                    data.deploy_data.progressbar = Some(pb.clone());
                    Some(pb)
                } else {
                    info!(
                        "Building profile `{}` for node `{}`",
                        profile_name, node_name
                    );
                    None
                };

                let build_result = deploy::push::build_profile(&data).await.map_err(|e| {
                    RunDeployError::BuildProfile(profile_name.clone(), node_name.clone(), e)
                });

                match build_result {
                    Ok(closure) => {
                        set.spawn(async move {
                            let data = data.clone();
                            if let Some(pb) = &pb {
                                pb.set_prefix(format!(
                                    "Pushing profile '{}' to host '{}'",
                                    profile_name, node_name
                                ));
                            }
                            let res =
                                deploy::push::push_profile(&data, &closure)
                                    .await
                                    .map_err(|e| {
                                        RunDeployError::PushProfile(
                                            profile_name.clone(),
                                            node_name.clone(),
                                            e,
                                        )
                                    });
                            if let Some(pb) = &pb {
                                match &res {
                                    Ok(()) => {
                                        pb.set_style(finish_style());
                                        pb.finish_with_message("Done!");
                                    }
                                    Err(e) => {
                                        pb.set_style(finish_style_error());
                                        pb.finish_with_message(format!("Error: {}", e));
                                    }
                                }
                            }
                            res.map(|()| (index, closure))
                        });
                    }
                    Err(e) => {
                        if let Some(pb) = &pb {
                            pb.set_style(finish_style_error());
                            pb.finish_with_message(format!("Error: {}", e));
                        }
                        // "spawn" a future that just returns the error when building locally fails
                        // this will ensure that the deployment is actually aborted in the error
                        // handling code below
                        set.spawn(async move { Err(e) });
                    }
                }
            }
            set.join_all().await
        }
    );

    // abort here if any build + push or push + build failed, and collect the
    // realised closure for every profile that made it through
    let mut closures = HashMap::new();
    for result in remote_results {
        closures.extend(result?);
    }
    for result in local_results {
        let (index, closure) = result?;
        closures.insert(index, closure);
    }

    // Run all activations
    // In case of an error, rollback any previoulsy made deployment.
    // Rollbacks adhere to the global seeting to auto_rollback and secondary
    // the profile's configuration
    let mut succeeded: Vec<(usize, &deploy::DeployData, &deploy::DeployDefs, &str)> = Vec::new();
    for (index, (_, deploy_data, deploy_defs)) in parts.iter().enumerate() {
        let closure = closures
            .get(&index)
            .expect("every profile should have a build closure recorded");
        if let Err(e) = deploy::deploy::deploy_profile_with_options(
            deploy_data,
            deploy_defs,
            closure,
            dry_activate,
            boot,
            test,
            demarcate_output,
            output_options,
        )
        .await
        {
            use deploy::deploy::DeployProfileError;
            match &e {
                DeployProfileError::SSHWait(_) => retained_roots.push(index),
                DeployProfileError::SSHActivate(err)
                    if !matches!(err, command::CommandError::ExitStatus(status, _)
                        if status.code().is_some_and(|code| code != 255)) =>
                {
                    retained_roots.push(index);
                }
                _ => {}
            }
            error!("{}", e);
            if dry_activate {
                info!("dry run, not rolling back");
            }
            if rollback_succeeded {
                info!("Revoking previous deploys");
                // revoking all previous deploys
                // (adheres to profile configuration if not set explicitely by
                //  the command line)
                for &(previous_index, deploy_data, deploy_defs, prev_closure) in &succeeded {
                    if deploy_data.merged_settings.auto_rollback.unwrap_or(true) {
                        let result = deploy::deploy::revoke_with_options(
                            deploy_data,
                            deploy_defs,
                            prev_closure,
                            demarcate_output,
                            output_options,
                        )
                        .await;
                        if let Err(err) = result {
                            if matches!(&err, deploy::deploy::RevokeProfileError::SSHRevoke(ssh_err)
                                if !matches!(ssh_err, command::CommandError::ExitStatus(status, _)
                                    if status.code().is_some_and(|code| code != 255)))
                            {
                                retained_roots.push(previous_index);
                            }
                            return Err(RunDeployError::RevokeProfile(
                                deploy_data.profile_name.to_string(),
                                deploy_data.node_name.to_string(),
                                err,
                            ));
                        }
                    }
                }
                return Err(RunDeployError::Rollback(deploy_data.node_name.to_string()));
            }
            return Err(RunDeployError::DeployProfile(
                deploy_data.profile_name.to_string(),
                deploy_data.node_name.to_string(),
                e,
            ));
        }
        succeeded.push((index, deploy_data, deploy_defs, closure.as_str()));
    }

    Ok(())
}

#[derive(Error, Debug)]
pub enum RunError {
    #[error("Failed to deploy profile: {0}")]
    DeployProfile(#[from] deploy::deploy::DeployProfileError),
    #[error("Failed to push profile: {0}")]
    PushProfile(#[from] deploy::push::PushProfileError),
    #[error("Failed to test for flake support: {0}")]
    FlakeTest(std::io::Error),
    #[error("Failed to check deployment: {0}")]
    CheckDeployment(#[from] CheckDeploymentError),
    #[error("remoteEval requires --skip-checks because flake checks can evaluate profiles on the controller")]
    RemoteEvalRequiresSkipChecks,
    #[error("Failed to evaluate deployment data: {0}")]
    GetDeploymentData(#[from] GetDeploymentDataError),
    #[error("Error parsing flake: {0}")]
    ParseFlake(#[from] deploy::ParseFlakeError),
    #[error("Error parsing arguments: {0}")]
    ParseArgs(#[from] clap::Error),
    #[error("Error initiating logger: {0}")]
    Logger(#[from] flexi_logger::FlexiLoggerError),
    #[error("{0}")]
    RunDeploy(#[from] RunDeployError),
}

/// Rejects CLI-forced `--remote-eval` combinations that can never work
/// remotely, before any deployment data is evaluated on the controller.
/// `--file` deployments are covered by `using_flakes == false`. Node/profile
/// names discovered in the flake (rather than given in the target fragment)
/// are validated again per-profile in `run_deploy`.
#[allow(clippy::result_large_err)]
fn validate_cli_forced_remote_eval(
    opts: &Opts,
    deploy_flakes: &[deploy::DeployFlake<'_>],
    using_flakes: bool,
) -> Result<(), RunDeployError> {
    if opts.remote_eval != Some(true) {
        return Ok(());
    }
    if !using_flakes
        || deploy_flakes
            .iter()
            .any(|flake| !deploy::push::is_pinned_github_flake(flake.repo))
    {
        return Err(RunDeployError::UnpinnedRemoteEval);
    }
    if !opts.extra_build_args.is_empty() {
        return Err(RunDeployError::RemoteEvalExtraArgs);
    }
    if opts.keep_result || opts.result_path.is_some() {
        return Err(RunDeployError::RemoteEvalResultLink);
    }
    for flake in deploy_flakes {
        for selector in flake.node.iter().chain(flake.profile.iter()) {
            if !remote_eval_selector_is_valid(selector) {
                return Err(RunDeployError::RemoteEvalSelector);
            }
        }
    }
    Ok(())
}

/// Whether any profile selected for deployment resolves to `remoteEval`,
/// honouring `--groups` filtering so unrelated remote profiles do not block
/// a local-only group deployment when checks are enabled.
fn deployment_requires_skip_checks(
    data: &[deploy::data::Data],
    cmd_overrides: &deploy::CmdOverrides,
) -> bool {
    data.iter().any(|deploy| {
        deploy.nodes.values().any(|node| {
            node.node_settings.profiles.values().any(|profile| {
                if let Some(groups) = &cmd_overrides.groups {
                    let selected = profile
                        .generic_settings
                        .groups
                        .iter()
                        .chain(node.generic_settings.groups.iter())
                        .chain(deploy.generic_settings.groups.iter())
                        .any(|g| groups.contains(g));
                    if !selected {
                        return false;
                    }
                }
                cmd_overrides
                    .remote_eval
                    .or(profile.generic_settings.remote_eval)
                    .or(node.generic_settings.remote_eval)
                    .or(deploy.generic_settings.remote_eval)
                    == Some(true)
            })
        })
    })
}

pub async fn run(args: Option<&ArgMatches>) -> Result<(), RunError> {
    let opts = match args {
        Some(o) => <Opts as FromArgMatches>::from_arg_matches(o)?,
        None => Opts::parse(),
    };

    let output_options = deploy::OutputOptions {
        emoji: !opts.no_emoji,
    };

    let (mp, _handle) = deploy::init_logger_with_options(
        opts.debug_logs,
        opts.log_dir.as_deref(),
        &deploy::LoggerType::Deploy,
        output_options,
    )?;

    let deploys = opts
        .clone()
        .targets
        .unwrap_or_else(|| vec![opts.clone().target.unwrap_or_else(|| ".".to_string())]);

    let deploy_flakes: Vec<DeployFlake> = if let Some(file) = &opts.file {
        deploys
            .iter()
            .map(|f| deploy::parse_file(file.as_str(), f.as_str()))
            .collect::<Result<Vec<DeployFlake>, ParseFlakeError>>()?
    } else {
        deploys
            .iter()
            .map(|f| deploy::parse_flake(f.as_str()))
            .collect::<Result<Vec<DeployFlake>, ParseFlakeError>>()?
    };

    let supports_flakes = test_flake_support().await.map_err(RunError::FlakeTest)?;
    let do_not_want_flakes = opts.file.is_some();

    if !supports_flakes {
        warn!(
            "A Nix version without flakes support was detected, support for this is work in progress"
        );
    }

    if do_not_want_flakes {
        warn!("The --file option for deployments without flakes is experimental");
    }

    let using_flakes = supports_flakes && !do_not_want_flakes;

    validate_cli_forced_remote_eval(&opts, &deploy_flakes, using_flakes)?;

    let cmd_overrides = deploy::CmdOverrides {
        ssh_user: opts.ssh_user,
        profile_user: opts.profile_user,
        ssh_opts: opts.ssh_opts,
        groups: opts.groups,
        fast_connection: opts.fast_connection,
        auto_rollback: opts.auto_rollback,
        hostname: opts.hostname,
        magic_rollback: opts.magic_rollback,
        temp_path: opts.temp_path,
        confirm_timeout: opts.confirm_timeout,
        activation_timeout: opts.activation_timeout,
        dry_activate: opts.dry_activate,
        remote_build: opts.remote_build,
        remote_eval: opts.remote_eval,
        sudo: opts.sudo,
        interactive_sudo: opts.interactive_sudo,
    };

    let data = get_deployment_data(
        using_flakes,
        &deploy_flakes,
        opts.remote_eval,
        &opts.extra_build_args,
    )
    .await?;
    if !opts.skip_checks {
        if deployment_requires_skip_checks(&data, &cmd_overrides) {
            return Err(RunError::RemoteEvalRequiresSkipChecks);
        }
        let mut set = std::collections::HashSet::new();
        deploy_flakes.iter().for_each(|item| {
            set.insert(item.repo);
        });

        for path in set {
            check_deployment(using_flakes, path, &opts.extra_build_args).await?;
        }
    }
    let result_path = opts.result_path.as_deref();
    run_deploy(
        deploy_flakes,
        data,
        using_flakes,
        opts.checksigs,
        opts.interactive,
        &cmd_overrides,
        opts.keep_result,
        result_path,
        &opts.extra_build_args,
        opts.debug_logs,
        opts.dry_activate,
        opts.boot,
        opts.test,
        &opts.log_dir,
        opts.rollback_succeeded.unwrap_or(true),
        opts.no_progress,
        !opts.no_demarcate_output,
        mp,
        output_options,
    )
    .await?;

    Ok(())
}

#[cfg(test)]
mod remote_eval_tests {
    use super::*;

    #[test]
    fn cli_remote_eval_has_three_states() {
        for (args, expected) in [
            (&["deploy", ".#node"][..], None),
            (&["deploy", "--remote-eval", ".#node"][..], Some(true)),
            (
                &["deploy", "--remote-eval=false", ".#node"][..],
                Some(false),
            ),
        ] {
            let opts = Opts::try_parse_from(args).unwrap();
            assert_eq!(opts.remote_eval, expected);
            assert_eq!(opts.target.as_deref(), Some(".#node"));
        }
    }

    #[test]
    fn nix_strings_escape_interpolation_and_quotes() {
        assert_eq!(nix_string(r#"a."${x}\b"#), r#""a.\"\${x}\\b""#);
    }

    const PINNED: &str = "github:example/deploy/0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn remote_eval_selectors_allow_dots_but_reject_dot_segments() {
        for valid in ["example.com", "node-1", "my_profile", "a.b_c-d", "system"] {
            assert!(remote_eval_selector_is_valid(valid), "{}", valid);
        }
        for invalid in ["", ".", "..", "a/b", "a b", "a#b", "a:b", "$(x)", r#"a"b"#] {
            assert!(!remote_eval_selector_is_valid(invalid), "{}", invalid);
        }
    }

    fn opts_from(args: &[&str]) -> Opts {
        Opts::try_parse_from(args).unwrap()
    }

    #[test]
    fn cli_forced_remote_eval_is_prevalidated() {
        // Pinned flake with a dotted (FQDN) node passes.
        let dotted_target = format!("{PINNED}#\"example.com\".system");
        let opts = opts_from(&["deploy", "--remote-eval", &dotted_target]);
        let flakes = [deploy::parse_flake(&dotted_target).unwrap()];
        assert!(validate_cli_forced_remote_eval(&opts, &flakes, true).is_ok());
        let pinned_node_target = format!("{PINNED}#node");
        let pinned_node_flakes = [deploy::parse_flake(&pinned_node_target).unwrap()];

        // Not CLI-forced: an unpinned flake is left for per-profile checks.
        let opts = opts_from(&["deploy", ".#node"]);
        let flakes = [deploy::parse_flake(".#node").unwrap()];
        assert!(validate_cli_forced_remote_eval(&opts, &flakes, true).is_ok());

        // Unpinned repo, and `--file` (using_flakes == false), are rejected.
        let opts = opts_from(&["deploy", "--remote-eval", ".#node"]);
        let flakes = [deploy::parse_flake(".#node").unwrap()];
        assert!(matches!(
            validate_cli_forced_remote_eval(&opts, &flakes, true),
            Err(RunDeployError::UnpinnedRemoteEval)
        ));
        assert!(matches!(
            validate_cli_forced_remote_eval(&opts, &pinned_node_flakes, false),
            Err(RunDeployError::UnpinnedRemoteEval)
        ));

        // Uppercase hex is a ref, not a rev, for Nix's github: fetcher.
        let opts = opts_from(&[
            "deploy",
            "--remote-eval",
            "github:example/deploy/0123456789ABCDEF0123456789ABCDEF01234567#node",
        ]);
        let flakes = [deploy::parse_flake(
            "github:example/deploy/0123456789ABCDEF0123456789ABCDEF01234567#node",
        )
        .unwrap()];
        assert!(matches!(
            validate_cli_forced_remote_eval(&opts, &flakes, true),
            Err(RunDeployError::UnpinnedRemoteEval)
        ));

        // Extra args after `--` and result links are rejected.
        let opts = opts_from(&[
            "deploy",
            "--remote-eval",
            &format!("{PINNED}#node"),
            "--",
            "--impure",
        ]);
        assert!(matches!(
            validate_cli_forced_remote_eval(&opts, &pinned_node_flakes, true),
            Err(RunDeployError::RemoteEvalExtraArgs)
        ));
        let opts = opts_from(&[
            "deploy",
            "--remote-eval",
            "--keep-result",
            &format!("{PINNED}#node"),
        ]);
        assert!(matches!(
            validate_cli_forced_remote_eval(&opts, &pinned_node_flakes, true),
            Err(RunDeployError::RemoteEvalResultLink)
        ));
        let opts = opts_from(&[
            "deploy",
            "--remote-eval",
            "--result-path",
            "./r",
            &format!("{PINNED}#node"),
        ]);
        assert!(matches!(
            validate_cli_forced_remote_eval(&opts, &pinned_node_flakes, true),
            Err(RunDeployError::RemoteEvalResultLink)
        ));

        // A selector supplied in the target fragment is rejected if invalid.
        let opts = opts_from(&["deploy", "--remote-eval", &format!("{PINNED}#node")]);
        let bad = deploy::DeployFlake {
            repo: PINNED,
            node: Some("a/b".to_string()),
            profile: None,
        };
        assert!(matches!(
            validate_cli_forced_remote_eval(&opts, &[bad], true),
            Err(RunDeployError::RemoteEvalSelector)
        ));
    }

    fn cmd_overrides(groups: Option<Vec<String>>) -> deploy::CmdOverrides {
        deploy::CmdOverrides {
            ssh_user: None,
            profile_user: None,
            ssh_opts: None,
            groups,
            fast_connection: None,
            auto_rollback: None,
            hostname: None,
            magic_rollback: None,
            temp_path: None,
            confirm_timeout: None,
            activation_timeout: None,
            sudo: None,
            interactive_sudo: None,
            dry_activate: false,
            remote_build: false,
            remote_eval: None,
        }
    }

    #[test]
    fn skip_checks_gate_honours_groups_filter() {
        let data: Vec<deploy::data::Data> = vec![serde_json::from_value(serde_json::json!({
            "nodes": {
                "node": {
                    "hostname": "target",
                    "profiles": {
                        "local": { "remoteEval": false, "groups": ["local"] },
                        "remote": {}
                    }
                }
            }
        }))
        .unwrap()];
        // Node-level remoteEval applies to the ungrouped `remote` profile.
        let mut data = data;
        data[0]
            .nodes
            .get_mut("node")
            .unwrap()
            .generic_settings
            .remote_eval = Some(true);

        // No group filter: the remote profile blocks checks.
        assert!(deployment_requires_skip_checks(&data, &cmd_overrides(None)));
        // Filtering to the local group only: the remote profile is skipped.
        assert!(!deployment_requires_skip_checks(
            &data,
            &cmd_overrides(Some(vec!["local".to_string()]))
        ));
        // Filtering to a group nothing selected by deployment_requires_skip_checks has in common is also filtered,
        // and selecting the (ungrouped) remote profile via a non-matching group does not resurrect it.
        assert!(!deployment_requires_skip_checks(
            &data,
            &cmd_overrides(Some(vec!["other".to_string()]))
        ));
    }
}
