<!--
SPDX-FileCopyrightText: 2020 Serokell <https://serokell.io/>
SPDX-FileCopyrightText: 2021 Yannik Sander <contact@ysndr.de>

SPDX-License-Identifier: MPL-2.0
-->

![deploy-rs logo](./docs/logo.svg "deploy-rs")

---

A Simple, multi-profile Nix-flake deploy tool.

[![crates.io](https://img.shields.io/crates/v/deploy-rs.svg)](https://crates.io/crates/deploy-rs)

Questions? Need help? Join us on Matrix: [`#deploy-rs:matrix.org`](https://matrix.to/#/#deploy-rs:matrix.org)

## Usage

Basic usage: `deploy [options] <flake>`.

Using this method all profiles specified in the given `<flake>` will be deployed (taking into account the [`profilesOrder`](#node)).

 Optionally the flake can be constrained to deploy just a single node (`my-flake#my-node`) or a profile (`my-flake#my-node.my-profile`).

If your profile or node name has a . in it, simply wrap it in quotes, and the flake path in quotes (to avoid shell escaping), for example 'my-flake#"myserver.com".system'.

Any "extra" arguments will be passed into the Nix calls, so for instance to deploy an impure profile, you may use `deploy . -- --impure` (note the explicit flake path is necessary for doing this).

You can try out this tool easily with `nix run`:
- `nix run github:serokell/deploy-rs your-flake`

You can also install it from [crates.io](https://crates.io/crates/deploy-rs) with `cargo install deploy-rs`, which needs Rust 1.85 or newer. This installs the `deploy` and `activate` binaries. deploy-rs still needs Nix on your machine to build and copy profiles.

If you want to deploy multiple flakes or a subset of profiles with one invocation, instead of calling `deploy <flake>` you can issue `deploy --targets <flake> [<flake> ...]` where `<flake>` is supposed to take the same format as discussed before.

Running in this mode, if any of the deploys fails, the deploy will be aborted and all successful deploys rolled back. `--rollback-succeeded false` can be used to override this behavior, otherwise the `auto-rollback` argument takes precedent.

You can also filter which profiles are deployed by group using `deploy --groups <group> [<group> ...]`. A profile is selected if any of the requested groups appears in its merged `groups` set.

If you require a signing key to push closures to your server, specify the path to it in the `LOCAL_KEY` environment variable.

Check out `deploy --help` for CLI flags! Remember to check there before making one-time changes to things like hostnames.

There is also an `activate` binary though this should be ignored, it is only used internally (on the deployed system) and for testing/hacking purposes.

## Ideas

`deploy-rs` is a simple Rust program that will take a Nix flake and use it to deploy any of your defined profiles to your nodes. This is _strongly_ based off of [serokell/deploy](https://github.com/serokell/deploy), designed to replace it and expand upon it.

### Multi-profile

This type of design (as opposed to more traditional tools like NixOps or morph) allows for lesser-privileged deployments, and the ability to update different things independently of each other. You can deploy any type of profile to any user, not just a NixOS profile to `root`.

### Magic Rollback

There is a built-in feature to prevent you making changes that might render your machine unconnectable or unusuable, which works by connecting to the machine after profile activation to confirm the machine is still available, and instructing the target node to automatically roll back if it is not confirmed. If you do not disable `magicRollback` in your configuration (see later sections) or with the CLI flag, you will be unable to make changes to the system which will affect you connecting to it (changing SSH port, changing your IP, etc).

## API

### Overall usage

`deploy-rs` is designed to be used with Nix flakes. There is a Flake-less mode of operation which will automatically be used if your available Nix version does not support flakes, however you will likely want to use a flake anyway, just with `flake-compat` (see [this wiki page](https://wiki.nixos.org/wiki/Flakes)) for usage).

`deploy-rs` also outputs a `lib` attribute, with tools used to make your definitions simpler and safer, including `deploy-rs.lib.${system}.activate` (see later section "Profile"), and `deploy-rs.lib.${system}.deployChecks` which will let `nix flake check` ensure your deployment is defined correctly.

There are full working deploy-rs Nix expressions in the [examples folder](./examples), and there is a JSON schema [here](./interface.json) which is used internally by the `deployChecks` mentioned above to validate your expressions.

A basic example of a flake that works with `deploy-rs` and deploys a simple NixOS configuration could look like this

```nix
{
  description = "Deployment for my server cluster";

  # For accessing `deploy-rs`'s utility Nix functions
  inputs.deploy-rs.url = "github:serokell/deploy-rs";

  outputs = { self, nixpkgs, deploy-rs }: {
    nixosConfigurations.some-random-system = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [ ./some-random-system/configuration.nix ];
    };

    deploy.nodes.some-random-system = {
        hostname = "some-random-system";
        profiles.system = {
          user = "root";
          path = deploy-rs.lib.x86_64-linux.activate.nixos self.nixosConfigurations.some-random-system;
        };
    };

    # This is highly advised, and will prevent many possible mistakes
    checks = builtins.mapAttrs (system: deployLib: deployLib.deployChecks self.deploy) deploy-rs.lib;
  };
}
```

In the above configuration, `deploy-rs` is built from the flake, not from nixpkgs. To take advantage of the nixpkgs binary cache, the deploy-rs package can be overwritten in an overlay:

```nix
{
  # ...
  outputs = { self, nixpkgs, deploy-rs }: let
    system = "x86_64-linux";
    # Unmodified nixpkgs
    pkgs = import nixpkgs { inherit system; };
    # nixpkgs with deploy-rs overlay but force the nixpkgs package
    deployPkgs = import nixpkgs {
      inherit system;
      overlays = [
        deploy-rs.overlays.default
        (self: super: { deploy-rs = { inherit (pkgs) deploy-rs; lib = super.deploy-rs.lib; }; })
      ];
    };
  in {
    # ...
    deploy.nodes.some-random-system.profiles.system = {
        user = "root";
        path = deployPkgs.deploy-rs.lib.activate.nixos self.nixosConfigurations.some-random-system;
    };
  };
}
```

### Profile

This is the core of how `deploy-rs` was designed, any number of these can run on a node, as any user (see further down for specifying user information). If you want to mimic the behaviour of traditional tools like NixOps or Morph, try just defining one `profile` called `system`, as root, containing a nixosSystem, and you can even similarly use [home-manager](https://github.com/nix-community/home-manager) on any non-privileged user.

```nix
{
  # A derivation containing your required software, and a script to activate it in `${path}/deploy-rs-activate`
  # For ease of use, `deploy-rs` provides a function to easily add the required activation script to any derivation
  # Both the working directory and `$PROFILE` will point to `profilePath`
  path = deploy-rs.lib.x86_64-linux.activate.custom pkgs.hello "./bin/hello";

  # An optional path to where your profile should be installed to, this is useful if you want to use a common profile name across multiple users, but would have conflicts in your node's profile list.
  # This will default to `"/nix/var/nix/profiles/system` if `user` is `root` and profile name is `system`,
  # `/nix/var/nix/profiles/per-user/root/$PROFILE_NAME` if profile name is different.
  # For non-root profiles will default to /nix/var/nix/profiles/per-user/$USER/$PROFILE_NAME if `/nix/var/nix/profiles/per-user/$USER` already exists,
  # and `${XDG_STATE_HOME:-$HOME/.local/state}/nix/profiles/$PROFILE_NAME` otherwise.
  profilePath = "/home/someuser/.local/state/nix/profiles/someprofile";

  # ...generic options... (see lower section)
}
```

The `deploy-rs.lib.<system>.activate` set provides a helper for each kind of profile:

- `activate.nixos <nixosConfiguration>` — activate a NixOS system (runs `switch-to-configuration`).
- `activate.home-manager <hmConfiguration>` — activate a home-manager generation.
- `activate.darwin <darwinConfiguration>` — activate a nix-darwin system.
- `activate.custom <drv> "<activation command>"` — wrap any derivation with a custom activation script (as shown above).
- `activate.profile <drv>` — install a package (or `buildEnv`) into the target user's nix3 `nix profile`, replacing any previous generation with the same name.
- `activate.noop <drv>` — deploy the closure without running any activation.

### Node

This defines a single node/server, and the profiles you intend it to run.

```nix
{
  # The hostname of your server. Can be overridden at invocation time with a flag.
  hostname = "my.server.gov";

  # An optional list containing the order you want profiles to be deployed.
  # This will take effect whenever you run `deploy` without specifying a profile, causing it to deploy every profile automatically.
  # Any profiles not in this list will still be deployed (in an arbitrary order) after those which are listed
  profilesOrder = [ "something" "system" ];

  profiles = {
    # Definition format shown above
    system = {};
    something = {};
  };

  # ...generic options... (see lower section)
}
```

### Deploy

This is the top level attribute containing all of the options for this tool

```nix
{
  nodes = {
    # Definition format shown above
    my-node = {};
    another-node = {};
  };

  # ...generic options... (see lower section)
}
```

### Generic options

This is a set of options that can be put in any of the above definitions, with the priority being `profile > node > deploy`

```nix
{
  # This is the user that deploy-rs will use when connecting.
  # If not specified anywhere, SSH decides: the `User` in your SSH config, or your own username
  sshUser = "admin";

  # This is the user that the profile will be deployed to (will use sudo if not the user SSH logs in as).
  # If `sshUser` is specified, this will be the default (though it will _not_ default to your own username)
  user = "root";

  # Which sudo command to use. Must accept at least two arguments:
  # the user name to execute commands as and the rest is the command to execute
  # This will default to "sudo -u" if not specified anywhere.
  sudo = "doas -u";

  # Whether to enable interactive sudo (password based sudo). Useful when using non-root sshUsers.
  # This defaults to `false`
  interactiveSudo = false;

  # This is an optional list of arguments that will be passed to SSH.
  sshOpts = [ "-p" "2121" ];

  # Optional groups used for filtering deployments.
  # Can be a string or a list of strings; values from profile > node > deploy are merged as a set (deduplicated).
  groups = [ "web" "prod" ];

  # Fast connection to the node. If this is true, copy the whole closure instead of letting the node substitute.
  # This defaults to `false`
  fastConnection = false;

  # If the previous profile should be re-activated if activation fails.
  # This defaults to `true`
  autoRollback = true;

  # See the earlier section about Magic Rollback for more information.
  # This defaults to `true`
  magicRollback = true;

  # The path which deploy-rs will use for temporary files, used by `magicRollback` to create an inotify watcher in for confirmations and by `remoteEval` for its temporary GC root on the target
  # If not specified, this will default to `/tmp`
  # (if `magicRollback` is in use, this _must_ be writable by `user`; if `remoteEval` in use, it must exist and be writable by `sshUser` on the target)
  tempPath = "/home/someuser/.deploy-rs";

  # Build the derivation on the target system.
  # Will also fetch all external dependencies from the target system's substituters.
  # This default to `false`
  remoteBuild = true;

  # Timeout for profile activation.
  # This defaults to 240 seconds.
  activationTimeout = 600;

  # Timeout for profile activation confirmation.
  # This defaults to 30 seconds.
  confirmTimeout = 60;
}
```

Some of these options can be provided during `deploy` invocation to override default values or values provided in your flake, see `deploy --help`.

### Evaluate and build on the target

Set `remoteEval = true` at the deploy, node, or profile level to evaluate the profile's derivation on the target. The most specific setting wins. Use `--remote-eval` or `--remote-eval=false` to override the flake settings. The default is `false`. Remote evaluation implies `remoteBuild = true` for that profile.

```console
deploy --skip-checks --remote-eval 'github:OWNER/REPO/FULL_COMMIT_SHA#node.profile'
```

The controller evaluates deployment metadata. The target evaluates and builds the selected profile's `path` as `sshUser`, using the existing SSH options. The usual profile user and rollback settings apply during activation.

Use a GitHub flake reference with a full 40-character **lowercase** hexadecimal commit SHA (e.g. `github:OWNER/REPO/0123456789abcdef0123456789abcdef01234567`) and locked inputs that both machines can access. Uppercase or mixed-case hex is treated by Nix's `github:` fetcher as a ref rather than a rev, so it is rejected. For private repositories, the target needs access on its own: configure e.g. `nix.conf` `access-tokens = github.com <token>` (or the equivalent netrc) for `sshUser` on the target, since the target — not the controller — fetches the flake. `nix` must also be on the non-interactive SSH `PATH` of `sshUser` (a `nix` that is only installed for interactive shells will not be found).

Use `--skip-checks` because flake checks can force profile derivations on the controller. Remote evaluation does not support local flakes, non-flake deployments, extra Nix arguments after `--`, or result links. Local flake support is deferred until archive transfer and lock identity are verified.

Node and profile names used with `remoteEval` must be non-empty, not `.` or `..`, and made only of letters, digits, `-`, `_`, or `.` — dots are allowed so FQDN node names such as `"example.com"` work.

Trust boundary: the store path returned by the target's evaluation (running as `sshUser`) is the path that gets activated, via `sudo` as `user` when `user` differs from `sshUser`. A compromised `sshUser`, or a malicious/hostile Nix configuration or flake on the target, can therefore return an arbitrary store path that deploy-rs will execute with sudo privileges. Only enable `remoteEval` with an `sshUser` you trust, and deploy-rs emits a warning when sudo activation is combined with `remoteEval`.

The build creates a temporary GC root on the target as `sshUser`, under the profile's `tempPath` (default `/tmp`), e.g. `/tmp/deploy-rs-root.*`. deploy-rs releases it after activation or rollback, or after a build failure prevents activation. If the controller is interrupted, cleanup fails, or SSH cannot confirm that activation or rollback exited, a root may remain under `tempPath`. Remove the specific abandoned directory's `result` link only after its deployment has stopped.

## About Serokell

deploy-rs is maintained and funded with ❤️ by [Serokell](https://serokell.io/).
The names and logo for Serokell are trademark of Serokell OÜ.

We love open source software! See [our other projects](https://serokell.io/community?utm_source=github) or [hire us](https://serokell.io/hire-us?utm_source=github) to design, develop and grow your idea!
