# SPDX-FileCopyrightText: 2024 Serokell <https://serokell.io/>
#
# SPDX-License-Identifier: MPL-2.0

{ pkgs , inputs , ... }:
let
  inherit (pkgs) lib;

  inherit (import "${pkgs.path}/nixos/tests/ssh-keys.nix" pkgs) snakeOilPrivateKey;

  # Include all build dependencies to be able to build profiles offline
  allDrvOutputs = pkg: pkgs.runCommand "allDrvOutputs" { refs = pkgs.writeClosure pkg.drvPath; } ''
    touch $out
    while read ref; do
      case $ref in
        *.drv)
          cat $ref >>$out
          ;;
      esac
    done <$refs
  '';

  mkTest = { name ? "", user ? "root", flakes ? true, isLocal ? true, deployArgs ? null
           , expectCancellationWithin ? null
           # Everything from invoking `deploy` onward. Defaults to one deploy of
           # `deployArgs` plus the generic package-installed check. Override for
           # tests needing multiple deploys, an expected failure, or custom checks.
           , deploySteps ? ''
             deploy_output = client.succeed("deploy ${deployArgs} 2>&1")

             # Make sure packages are present after deployment
             server.succeed("su ${user} -l -c 'hello | figlet' >&2")
           ''
           }: let
    nodes = {
      server = { nodes, ... }: {
        imports = [
         ./server.nix
         (import ./common.nix { inherit inputs pkgs flakes; })
        ];
        virtualisation.additionalPaths = lib.optionals (!isLocal) [
          pkgs.hello
          pkgs.figlet
          (allDrvOutputs nodes.server.system.build.toplevel)
          pkgs.deploy-rs.deploy-rs
        ];
      };
      client = { nodes, ... }: {
        imports = [ (import ./common.nix { inherit inputs pkgs flakes; }) ];
        environment.systemPackages = [ pkgs.deploy-rs.deploy-rs ];
        # nix evaluation takes a lot of memory, especially in non-flake usage
        virtualisation.memorySize = lib.mkForce 4096;
        virtualisation.additionalPaths = lib.optionals isLocal [
          pkgs.hello
          pkgs.figlet
          (allDrvOutputs nodes.server.system.build.toplevel)
        ];
      };
    };

    flakeInputs = ''
      deploy-rs.url = "${../..}";
      deploy-rs.inputs.utils.follows = "utils";
      deploy-rs.inputs.flake-compat.follows = "flake-compat";

      nixpkgs.url = "${inputs.nixpkgs}";
      utils.url = "${inputs.utils}";
      utils.inputs.systems.follows = "systems";
      systems.url = "${inputs.utils.inputs.systems}";
      flake-compat.url = "${inputs.flake-compat}";
      flake-compat.flake = false;

      enable-flakes.url = "${builtins.toFile "use-flakes" (if flakes then "true" else "false")}";
      enable-flakes.flake = false;
    '';

    flake = builtins.toFile "flake.nix"
      (lib.replaceStrings [ "##inputs##" ] [ flakeInputs ] (builtins.readFile ./deploy-flake.nix));

    flakeCompat = builtins.toFile "default.nix" ''
      (import
        (
          let
            lock = builtins.fromJSON (builtins.readFile ./flake.lock);
          in
          fetchTarball {
            url = "https://not-used-we-fetch-by-hash";
            sha256 = lock.nodes.flake-compat.locked.narHash;
          }
        )
        { src = ./.; }
      ).defaultNix
    '';

  in pkgs.nixosTest {
    inherit nodes name;

    testScript = { nodes }: let
      serverNetworkJSON = pkgs.writeText "server-network.json"
        (builtins.toJSON nodes.server.system.build.networkConfig);
    in ''
      start_all()

      # Prepare
      client.succeed("mkdir tmp && cd tmp")
      client.succeed("cp ${flake} ./flake.nix")
      client.succeed("cp ${flakeCompat} ./default.nix")
      client.succeed("cp ${./server.nix} ./server.nix")
      client.succeed("cp ${./common.nix} ./common.nix")
      client.succeed("cp ${serverNetworkJSON} ./network.json")
      client.succeed("nix --extra-experimental-features flakes flake lock")

      # Setup SSH key
      client.succeed("mkdir -m 700 /root/.ssh")
      client.succeed('cp --no-preserve=mode ${snakeOilPrivateKey} /root/.ssh/id_ed25519')
      client.succeed("chmod 600 /root/.ssh/id_ed25519")

      # Test SSH connection
      server.wait_for_open_port(22)
      client.wait_for_unit("network.target")
      client.succeed(
        "ssh -o UserKnownHostsFile=/dev/null -o StrictHostKeyChecking=no server 'echo hello world' >&2",
        timeout=30
      )

      ${if expectCancellationWithin != null then ''
      # Activation is expected to fail. Assert the wait process is cancelled
      # rather than blocking until activation_timeout, so deploy returns quickly.
      import time
      start = time.time()
      out = client.fail("deploy ${deployArgs} 2>&1")
      elapsed = time.time() - start
      assert elapsed < ${toString expectCancellationWithin}, f"deploy took {elapsed}s, expected cancellation within ${toString expectCancellationWithin}s"
      # Fail on the activation error, not on some other error that happens to be quick.
      assert "intentional activation failure" in out, f"deploy failed for an unexpected reason: {out}"
      '' else ''
      # Make sure the hello and figlet packages are missing
      server.fail("su ${user} -l -c 'hello | figlet'")

      ${deploySteps}
      ''}
    '';
  };
in {
  # Deployment with client-side build
  local-build = mkTest {
    name = "local-build";
    deployArgs = "-s .#server -- --offline";
  };
  # Deployment with server-side build
  remote-build = mkTest {
    name = "remote-build";
    isLocal = false;
    deployArgs = "-s .#server --remote-build -- --offline";
  };
  non-flake-remote-build = mkTest {
    name = "non-flake-remote-build";
    isLocal = false;
    flakes = false;
    deployArgs = "-s .#server --remote-build";
  };
  # Deployment with overridden options
  options-overriding = mkTest {
    name = "options-overriding";
    deployArgs = lib.concatStrings [
      "-s .#server-override"
      " --hostname server --profile-user root --ssh-user root --sudo 'sudo -u'"
      " --ssh-opts='-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null'"
      " --confirm-timeout 30 --activation-timeout 30"
      " -- --offline"
    ];
  };
  # User profile deployment
  profile = mkTest {
    name = "profile";
    user = "deploy";
    deployArgs = "-s .#profile -- --offline";
  };
  hyphen-ssh-opts-regression = mkTest {
    name = "profile";
    user = "deploy";
    deployArgs = "-s .#profile --ssh-opts '-p 22 -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null' -- --offline";
  };
  # Deployment using a non-flake nix
  non-flake-build = mkTest {
    name = "non-flake-build";
    flakes = false;
    deployArgs = "-s .#server";
  };
  non-flake-with-flakes = mkTest {
    name = "non-flake-with-flakes";
    flakes = true;
    deployArgs = "--file . --targets server";
  };
  # Verify activation failure triggers cancellation of the wait process,
  # rather than waiting for the full activation timeout.
  activation-failure-cancellation = mkTest {
    name = "activation-failure-cancellation";
    deployArgs = "-s .#failing-server --activation-timeout 60 -- --offline";
    expectCancellationWithin = 30;
  };
  # Pure-evaluation test for the drvPath auto-extraction. Runs without a VM.
  transform-deploy = import ./transform-deploy.nix { inherit pkgs; };
  # e2e test for #261: lines forwarded from the server are prefixed with the
  # fax machine emoji, both on stdout and stderr, while genuinely local
  # output (deploy-rs's own log lines) is left unprefixed.
  prefix-demarcation = mkTest {
    name = "prefix-demarcation";
    user = "deploy";
    deploySteps = ''
      deploy_output = client.succeed("deploy -s .#prefix-demarcation -- --offline 2>&1")

      assert "📠 prefix-demarcation │ PREFIX_TEST_STDOUT_MARKER" in deploy_output, deploy_output
      assert "📠 prefix-demarcation │ PREFIX_TEST_STDERR_MARKER" in deploy_output, deploy_output
      assert "Deployment confirmed." in deploy_output, deploy_output
      assert "📠 prefix-demarcation │ Deployment confirmed." not in deploy_output, deploy_output
    '';
  };
  # e2e test for #261's revoke() fix. A later profile fails during a
  # multi-profile deploy, so deploy-rs rolls back the profile that already
  # succeeded. The rollback re-runs the old activation script over its own
  # fresh SSH session, so it must get demarcated too.
  revoke-demarcation = mkTest {
    name = "revoke-demarcation";
    user = "deploy";
    deploySteps = ''
      # Deploy both profiles: echo-markers succeeds, always-fail fails,
      # triggering deploy-rs's revoke() on echo-markers. There is only one
      # generation yet, so the rollback itself fails too, but that
      # failure's own remote output must still be demarcated correctly.
      deploy_output = client.fail("deploy -s .#revoke-demarcation -- --offline 2>&1")

      assert "📠 revoke-demarcation │ PREFIX_TEST_STDOUT_MARKER" in deploy_output, deploy_output
      assert "📠 revoke-demarcation │ PREFIX_TEST_STDERR_MARKER" in deploy_output, deploy_output
      assert "📠 revoke-demarcation │ ALWAYS_FAIL_MARKER" in deploy_output, deploy_output
      assert "Revoking previous deploys" in deploy_output, deploy_output
      assert "📠 revoke-demarcation │ Revoking previous deploys" not in deploy_output, deploy_output
      assert "📠 revoke-demarcation │ error: no profile version older than the current" in deploy_output, deploy_output
    '';
  };
  # e2e test for --no-demarcate-output: the prefix must disappear entirely,
  # without breaking the deploy itself.
  no-demarcate-output = mkTest {
    name = "no-demarcate-output";
    user = "deploy";
    deploySteps = ''
      deploy_output = client.succeed(
        "deploy --no-demarcate-output -s .#prefix-demarcation -- --offline 2>&1"
      )

      assert "PREFIX_TEST_STDOUT_MARKER" in deploy_output, deploy_output
      assert "PREFIX_TEST_STDERR_MARKER" in deploy_output, deploy_output
      assert "Deployment confirmed." in deploy_output, deploy_output
      assert "📠" not in deploy_output, deploy_output
    '';
  };
  # e2e test for --no-emoji (#360): deploy-rs's own log lines, the remote
  # activate and wait log lines, and the demarcation prefix all lose their
  # emoji. Checking the remote lines also checks that deploy passes the flag
  # on to activate-rs.
  no-emoji = mkTest {
    name = "no-emoji";
    user = "deploy";
    deploySteps = ''
      deploy_output = client.succeed("deploy --no-emoji -s .#prefix-demarcation -- --offline 2>&1")

      assert "[remote] prefix-demarcation | PREFIX_TEST_STDOUT_MARKER" in deploy_output, deploy_output
      assert "[remote] prefix-demarcation | PREFIX_TEST_STDERR_MARKER" in deploy_output, deploy_output
      assert "[remote] prefix-demarcation | [activate] [" in deploy_output, deploy_output
      assert "[deploy] [" in deploy_output, deploy_output
      assert "Deployment confirmed." in deploy_output, deploy_output
      for emoji in ["📠", "🚀", "⭐", "👀", "↩️", "ℹ️", "⚠️", "❌", "✅"]:
          assert emoji not in deploy_output, deploy_output
    '';
  };
  # e2e test for --no-emoji on the rollback path: the remote revoke command
  # must get the flag too.
  revoke-no-emoji = mkTest {
    name = "revoke-no-emoji";
    user = "deploy";
    deploySteps = ''
      deploy_output = client.fail("deploy --no-emoji -s .#revoke-demarcation -- --offline 2>&1")

      assert "[remote] revoke-demarcation | ALWAYS_FAIL_MARKER" in deploy_output, deploy_output
      assert "Revoking previous deploys" in deploy_output, deploy_output
      assert "[remote] revoke-demarcation | [revoke] [" in deploy_output, deploy_output
      for emoji in ["📠", "🚀", "⭐", "👀", "↩️", "ℹ️", "⚠️", "❌", "✅"]:
          assert emoji not in deploy_output, deploy_output
    '';
  };
  rollback-after-failed-activation = mkTest {
    name = "rollback-after-failed-activation";
    deploySteps = ''
      import time

      client.succeed("deploy -s .#rollback-good -- --offline 2>&1")
      server.succeed("grep -qx good /tmp/rollback-test-generation")

      start = time.time()
      deploy_output = client.fail("deploy -s .#rollback-bad --activation-timeout 60 -- --offline 2>&1")
      elapsed = time.time() - start

      assert "ROLLBACK_BAD_MARKER" in deploy_output, deploy_output
      assert elapsed < 30, f"deploy took {elapsed}s, expected it to return before the activation timeout"

      generations = server.succeed("nix-env -p /nix/var/nix/profiles/per-user/root/rollback --list-generations")
      assert len(generations.splitlines()) == 1, generations
      server.succeed("grep -qx good /tmp/rollback-test-generation")
    '';
  };
  # e2e test for #208. The node sets `user` but not `sshUser`, so deploy-rs must
  # leave the login user to the client's SSH config. That user is `user`, so
  # activation must run as it without sudo. Logging in as root and then using
  # sudo fails the assert, and using sudo as `deploy` fails, as it has no rights.
  ssh-config-user = mkTest {
    name = "ssh-config-user";
    user = "deploy";
    deploySteps = ''
      client.succeed(
        "printf 'Host server\\n  User deploy\\n  StrictHostKeyChecking no\\n  UserKnownHostsFile /dev/null\\n'"
        " > /root/.ssh/config"
      )
      client.succeed("deploy -s .#ssh-config-user -- --offline >&2")

      login = server.succeed("cat /tmp/deploy-rs-login-user").strip()
      assert login == "deploy no-sudo", f"expected a login as deploy without sudo, got {login!r}"
    '';
  };
}
