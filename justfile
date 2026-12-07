# Dev tasks. `just` lists them. Needs bash (on Windows, Git Bash).

set shell := ["bash", "-euo", "pipefail", "-c"]

root := justfile_directory()
# The cargo profile of every build and test here: `dev`, the everyday build (the default), or
# `release`, the optimized build, slow to build: only on request, given before the task:
# `just profile=release build` (or `try`, `check`). `reload`, `toggle` and `run` follow the
# profile the running `just try` was given.
profile := "dev"
profile_flag := if profile == "dev" { "" } else if profile == "release" { "--release" } else { error("profile is dev or release, not " + profile) }
profile_dir := if profile == "dev" { "debug" } else { "release" }
tk := root / "target" / profile_dir / "tomakast"
wasm := root / "target/plugins/wasm32-wasip2" / profile_dir
# Cargo through tools/cargo-live.py, which records the builds each task uses; after `build`,
# `reload` and `check`, `_sweep` deletes the old builds no task uses any more.
cargo := if os() == "windows" { "cargo" } else { "tools/cargo-live.py cargo" }
# The home of `just try`, kept between runs (and reboots); `just try fresh` starts it over.
# Never your real one: `try fresh` deletes it.
home := env_var_or_default("XDG_STATE_HOME", home_directory() / ".local/state") / "tk-try"
# The `tomakast` of the running `just try`, of the profile it was given (shell code).
try_tk := "$(if [ \"$(cat '" + home + "/.just-profile' 2>/dev/null)\" = release ]; then echo '" + root / "target/release/tomakast'; else echo '" + root / "target/debug/tomakast'; fi)"

# List the tasks.
default:
    @just --list --unsorted

# Build the app, its raster helper and the plugins `just try` installs: calc, weather and translator. The dev build; `just profile=release build` for the optimized one. kitchen-sink, the host tests' plugin, is built by those tests.
build: && _sweep
    {{ cargo }} build {{ profile_flag }} -p tomakast-app
    # The raster helper the launcher runs for plugin images; found next to `tomakast`.
    {{ cargo }} build {{ profile_flag }} -p tomakast-ui --bin tomakast-raster
    for p in calc weather translator; do \
        CARGO_TARGET_DIR=target/plugins {{ cargo }} build {{ profile_flag }} --target wasm32-wasip2 \
            --manifest-path plugins/$p/Cargo.toml; \
    done

# Run the daemon in its own home (not your real one) with fresh builds of calc, weather and translator, the demo module on and the keyboard grabbed. The home is kept between runs: settings, approvals, widgets and caches stay. A new home gets the weather on Home (a quarter `now` and a single `today`). Words, in any order: `fresh` deletes the home first; `approve` approves the plugins up front, skipping the review; `nokeys` keeps `TOMAKAST_NO_KEYBOARD=1`: no global hotkey, nothing grabbed, for runs that must not take the keyboard. E.g. `just try fresh approve nokeys`. It logs at `RUST_LOG`, else `info,tomakast_ui=debug`, in colour unless `NO_COLOR` is set. Ctrl+C (or killing the daemon) stops it. The dev build; `just profile=release try` runs the optimized one.
try *words: build
    #!/usr/bin/env bash
    set -euo pipefail
    home='{{ home }}'
    case "$home" in */tk-try) ;; *) echo "refusing to use $home" >&2; exit 1 ;; esac
    fresh='' approve='' keys=yes
    for w in {{ words }}; do
        case "$w" in
            fresh) fresh=yes ;;
            approve) approve=yes ;;
            nokeys) keys='' ;;
            *) echo "just try: unknown word '$w' (fresh, approve, nokeys)" >&2; exit 1 ;;
        esac
    done
    if [ -n "$fresh" ]; then rm -rf "$home"; fi
    mkdir -p "$home/plugins/calc" "$home/plugins/weather" "$home/plugins/translator"
    # `reload`, `toggle` and `run` build and run with the profile of this run.
    echo '{{ profile }}' > "$home/.just-profile"
    cp plugins/calc/plugin.toml "$home/plugins/calc/"
    cp '{{ wasm }}/calc.wasm' "$home/plugins/calc/plugin.wasm"
    cp plugins/weather/plugin.toml "$home/plugins/weather/"
    cp '{{ wasm }}/weather.wasm' "$home/plugins/weather/plugin.wasm"
    cp plugins/translator/plugin.toml "$home/plugins/translator/"
    cp -r plugins/translator/flags "$home/plugins/translator/"
    cp '{{ wasm }}/translator.wasm' "$home/plugins/translator/plugin.wasm"
    if [ ! -e "$home/config.toml" ]; then
        printf '%s\n' '[[home.widgets]]' 'widget = "weather/now"' 'size = "quarter"' '' \
            '[[home.widgets]]' 'widget = "weather/today"' 'size = "single"' > "$home/config.toml"
    fi
    # Approvals given before stay; a plugin whose build changed is approved again.
    if [ -n "$approve" ]; then
        {{ cargo }} build -q {{ profile_flag }} -p tomakast-plugin-host --example approve_plugin
        for p in calc weather translator; do
            'target/{{ profile_dir }}/examples/approve_plugin' "$home/tomakast.db" "$home/plugins/$p"
        done
    fi
    # KDE keeps hotkeys grabbed after the daemon exits: release them.
    # Without the keyboard nothing was bound, and releasing would touch the desktop's own.
    if [ -n "$keys" ]; then
        trap '"{{ tk }}" release-hotkeys' EXIT
        unset TOMAKAST_NO_KEYBOARD
    else
        export TOMAKAST_NO_KEYBOARD=1
    fi
    echo "home: $home (kept; just try fresh starts over)"
    echo "toggle from another terminal: just toggle    log: just log"
    # NO_COLOR, when set, is passed through as it is.
    TOMAKAST_HOME="$home" TOMAKAST_DEMO=1 RUST_LOG="${RUST_LOG:-info,tomakast_ui=debug}" \
        '{{ tk }}' daemon 2> "$home/daemon.log"

# Rebuild the plugins and put them into the running `just try`: the launcher reloads a plugin whose files changed, without a restart. A change of the launcher itself still needs `just try` again. It builds with the profile `just try` was given.
reload: && _sweep
    #!/usr/bin/env bash
    set -euo pipefail
    home='{{ home }}'
    [ -d "$home/plugins" ] || { echo "no home of just try ($home): run just try first" >&2; exit 1; }
    flag='' out=debug
    if [ "$(cat "$home/.just-profile" 2>/dev/null)" = release ]; then flag=--release out=release; fi
    for p in calc weather translator; do
        CARGO_TARGET_DIR=target/plugins {{ cargo }} build -q $flag --target wasm32-wasip2 \
            --manifest-path plugins/$p/Cargo.toml
    done
    for p in calc weather translator; do
        dir="$home/plugins/$p"
        mkdir -p "$dir"
        cp plugins/$p/plugin.toml "$dir/"
        if [ -d plugins/$p/flags ]; then cp -r plugins/$p/flags "$dir/"; fi
        # The wasm last: its change is the one the launcher reloads on.
        cp "target/plugins/wasm32-wasip2/$out/$p.wasm" "$dir/plugin.wasm"
    done
    echo "plugins copied into $home: a running launcher reloads the changed ones"

# Show or hide the launcher of `just try`.
toggle:
    @TOMAKAST_HOME='{{ home }}' "{{ try_tk }}" toggle

# Run an item or command of `just try` by id, e.g. `just run weather/refresh`.
run id:
    @TOMAKAST_HOME='{{ home }}' "{{ try_tk }}" run '{{ id }}'

# Follow the log of `just try`.
log:
    tail -f '{{ home }}/daemon.log'

# Install tomakast for everyday use (Linux), the optimized build: `tomakast` and its raster helper in ~/.local/bin, the plugins calc, weather and translator in your data folder (~/.local/share/tomakast/plugins), approved (you built them from this source), and an app-menu entry that opens the launcher. A systemd user service, tomakast.service, runs the launcher in your graphical session and starts it again after a crash; "Start at login" in the settings turns it on and off at login. Log: `journalctl --user -u tomakast`. A running daemon is stopped first, and the new one started. Without systemd, or where the session never reaches graphical-session.target (some Hyprland, Sway or niri setups), an XDG autostart entry starts it at login instead, if the desktop runs those, and nothing restarts it after a crash. Never touches the home of `just try`. `just uninstall` removes it all but your settings and data.
[linux]
install:
    #!/usr/bin/env bash
    set -euo pipefail
    [ "$(uname -s)" = Linux ] || { echo "just install is for Linux" >&2; exit 1; }
    # The real home, as `tomakast` finds it.
    unset TOMAKAST_HOME
    bin="$HOME/.local/bin"
    share="${XDG_DATA_HOME:-$HOME/.local/share}"
    data="$share/tomakast"
    just profile=release build
    {{ cargo }} build -q --release -p tomakast-plugin-host --example approve_plugin
    # Stop the running daemon before its files are replaced.
    if systemctl --user is-active --quiet tomakast.service 2>/dev/null; then
        systemctl --user stop tomakast.service
    fi
    # One started another way: by hand, or by the autostart entry of an earlier version.
    if ! target/release/tomakast quit 2>/dev/null; then
        echo "a tomakast daemon of an earlier build is running and does not know 'tomakast quit':" \
            "stop it, then run just install again" >&2
        exit 1
    fi
    mkdir -p "$bin"
    install -m755 target/release/tomakast "$bin/tomakast"
    # Found next to `tomakast`.
    install -m755 target/release/tomakast-raster "$bin/tomakast-raster"
    for p in calc weather translator; do
        dir="$data/plugins/$p"
        mkdir -p "$dir"
        cp plugins/$p/plugin.toml "$dir/"
        if [ -d plugins/$p/flags ]; then rm -rf "$dir/flags"; cp -r plugins/$p/flags "$dir/"; fi
        cp "target/plugins/wasm32-wasip2/release/$p.wasm" "$dir/plugin.wasm"
        target/release/examples/approve_plugin "$data/tomakast.db" "$dir"
    done
    # A bare `tomakast` opens the launcher, starting the service first when it is not running.
    mkdir -p "$share/applications"
    printf '%s\n' '[Desktop Entry]' 'Type=Application' 'Name=tomakast' 'GenericName=Launcher' \
        'Comment=Search and run apps, files and commands' "Exec=\"$bin/tomakast\"" \
        'Icon=system-search' 'Terminal=false' 'StartupNotify=false' 'Categories=Utility;' \
        'Keywords=search;run;apps;' > "$share/applications/tomakast.desktop"
    # The unit (or the autostart entry) is written by the installed binary, as each start does.
    backend="$("$bin/tomakast" apply-autostart)"
    case "$backend" in
        # Starts it even when "Start at login" is off (the unit is disabled then).
        systemd) systemctl --user restart tomakast.service ;;
        *) setsid -f "$bin/tomakast" daemon > /dev/null 2>&1 < /dev/null ;;
    esac
    echo "installed: $bin/tomakast, plugins in $data/plugins, menu entry tomakast"
    if [ "$backend" = systemd ]; then
        echo "running as tomakast.service: systemctl --user status tomakast    log: journalctl --user -u tomakast"
    else
        echo "running; at login an XDG autostart entry starts it (no systemd session target here)"
    fi
    case ":$PATH:" in *":$bin:"*) ;; *) echo "note: $bin is not on your PATH" ;; esac

# Sign a bundle (macOS), its helper first and then the app, so that macOS keeps its permission grants across installs: with the identity TOMAKAST_SIGN_IDENTITY names, else your Developer ID, else a self-signed "tomakast local" certificate, else ad hoc, which macOS asks permissions for again after each install. Each is tried once.
[macos]
_sign app label:
    #!/usr/bin/env bash
    set -euo pipefail
    app='{{ app }}'
    # No hardened runtime (`--options runtime`): it would need entitlements.
    sign() {
        codesign --force --sign "$1" "$app/Contents/MacOS/tomakast-raster" &&
            codesign --force --sign "$1" --identifier '{{ label }}' "$app"
    }
    named="${TOMAKAST_SIGN_IDENTITY:-}"
    if [ -n "$named" ]; then
        if sign "$named"; then exit 0; fi
        echo "TOMAKAST_SIGN_IDENTITY names \"$named\", which could not sign tomakast.app; trying the others" >&2
    fi
    # `|| true`: no identity at all (or no `security`) must not end the install.
    developer="$(security find-identity -v -p codesigning | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -1 || true)"
    if [ -n "$developer" ] && [ "$developer" != "$named" ] && sign "$developer"; then exit 0; fi
    # Tried without checking for it first: `security find-identity -v` may not list an untrusted self-signed one.
    if [ "$named" != 'tomakast local' ] && sign 'tomakast local'; then exit 0; fi
    sign -
    if [ -n "$named" ]; then
        printf '%s\n' "tomakast.app is signed ad hoc: TOMAKAST_SIGN_IDENTITY names \"$named\", which could not sign it," \
            'and macOS may ask for permissions again after each install. Check the name against' \
            '`security find-identity -v -p codesigning`, then run just install again.'
    else
        printf '%s\n' 'tomakast.app is signed ad hoc: macOS may ask for permissions again after each install.' \
            'For a stable signature, create a code-signing certificate once: Keychain Access →' \
            'Certificate Assistant → Create a Certificate…, Name "tomakast local", Identity Type' \
            '"Self Signed Root", Certificate Type "Code Signing". Then run just install again.'
    fi

# Remove what `just install` installed: the service, the binaries, the bundled plugins and the menu entry. The launcher is stopped first. Your settings (~/.config/tomakast) and data (~/.local/share/tomakast) stay.
[linux]
uninstall:
    #!/usr/bin/env bash
    set -euo pipefail
    [ "$(uname -s)" = Linux ] || { echo "just uninstall is for Linux" >&2; exit 1; }
    unset TOMAKAST_HOME
    bin="$HOME/.local/bin"
    share="${XDG_DATA_HOME:-$HOME/.local/share}"
    config="${XDG_CONFIG_HOME:-$HOME/.config}"
    data="$share/tomakast"
    unit="$config/systemd/user/tomakast.service"
    if [ -e "$unit" ]; then
        systemctl --user disable --now --quiet tomakast.service
    fi
    if [ -x "$bin/tomakast" ]; then
        # One started another way: by the autostart entry, or by hand.
        "$bin/tomakast" quit 2>/dev/null
        # KDE keeps the shortcuts after the daemon exits.
        "$bin/tomakast" release-hotkeys || true
    fi
    if [ -e "$unit" ]; then
        rm -f "$unit"
        systemctl --user daemon-reload
        systemctl --user reset-failed tomakast.service 2>/dev/null || true
    fi
    rm -f "$config/autostart/tomakast.desktop" "$share/applications/tomakast.desktop"
    rm -f "$bin/tomakast" "$bin/tomakast-raster"
    for p in calc weather translator; do rm -rf "$data/plugins/$p"; done
    echo "uninstalled; kept your settings ($config/tomakast) and data ($data)"

# Install tomakast for everyday use (macOS), the optimized build: tomakast.app in ~/Applications (Spotlight and Finder open the launcher), signed so that macOS keeps its permission grants across installs (with the identity TOMAKAST_SIGN_IDENTITY names, else your Developer ID, else a self-signed "tomakast local" certificate, else ad hoc), the `tomakast` command in ~/.local/bin, the plugins calc, weather and translator in your data folder (~/Library/Application Support/tomakast/plugins), approved (you built them from this source). While "Start at login" is on (the default), a launchd agent starts the launcher at login and again after a crash; with it off, nothing restarts it after one. Log: ~/Library/Logs/tomakast.log. A running launcher is stopped first, and the new one started. Never touches the home of `just try`. `just uninstall` removes it all but your settings and data.
[macos]
install:
    #!/usr/bin/env bash
    set -euo pipefail
    unset TOMAKAST_HOME
    app="$HOME/Applications/tomakast.app"
    exe="$app/Contents/MacOS/tomakast"
    bin="$HOME/.local/bin"
    data="$HOME/Library/Application Support/tomakast"
    label=app.tomakast
    agent="$HOME/Library/LaunchAgents/$label.plist"
    gui="gui/$(id -u)"
    just profile=release build
    {{ cargo }} build -q --release -p tomakast-plugin-host --example approve_plugin
    # Stop the running launcher: it exits 0, which its agent does not restart; then unload the agent.
    if ! target/release/tomakast quit 2>/dev/null; then
        echo "a tomakast daemon of an earlier build is running and does not know 'tomakast quit':" \
            "stop it, then run just install again" >&2
        exit 1
    fi
    launchctl bootout "$gui/$label" 2>/dev/null || true
    for _ in $(seq 50); do
        launchctl print "$gui/$label" > /dev/null 2>&1 || break
        sleep 0.2
    done
    # A new bundle each time: a binary replaced in place may be refused to run.
    rm -rf "$app"
    mkdir -p "$app/Contents/MacOS"
    install -m755 target/release/tomakast "$exe"
    # Found next to `tomakast`.
    install -m755 target/release/tomakast-raster "$app/Contents/MacOS/tomakast-raster"
    version="$(target/release/tomakast --version | awk '{ print $2 }')"
    calendar_use='tomakast shows your upcoming events and lets you join meetings.'
    printf '%s\n' '<?xml version="1.0" encoding="UTF-8"?>' \
        '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">' \
        '<plist version="1.0">' '<dict>' \
        '<key>CFBundleExecutable</key><string>tomakast</string>' \
        "<key>CFBundleIdentifier</key><string>$label</string>" \
        '<key>CFBundleName</key><string>tomakast</string>' \
        '<key>CFBundlePackageType</key><string>APPL</string>' \
        "<key>CFBundleShortVersionString</key><string>$version</string>" \
        "<key>CFBundleVersion</key><string>$version</string>" \
        '<key>NSHighResolutionCapable</key><true/>' \
        "<key>NSCalendarsFullAccessUsageDescription</key><string>$calendar_use</string>" \
        "<key>NSCalendarsUsageDescription</key><string>$calendar_use</string>" \
        '</dict>' '</plist>' > "$app/Contents/Info.plist"
    just _sign "$app" "$label"
    # So that Spotlight finds it at once.
    /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister \
        -f "$app" 2>/dev/null || true
    # The command runs the bundle's binary, so its helper is found next to it.
    mkdir -p "$bin"
    printf '#!/bin/sh\nexec "%s" "$@"\n' "$exe" > "$bin/tomakast"
    chmod 755 "$bin/tomakast"
    for p in calc weather translator; do
        dir="$data/plugins/$p"
        mkdir -p "$dir"
        cp plugins/$p/plugin.toml "$dir/"
        if [ -d plugins/$p/flags ]; then rm -rf "$dir/flags"; cp -r plugins/$p/flags "$dir/"; fi
        cp "target/plugins/wasm32-wasip2/release/$p.wasm" "$dir/plugin.wasm"
        target/release/examples/approve_plugin "$data/tomakast.db" "$dir"
    done
    # The agent is written (or removed) by the installed binary, as each start does.
    "$exe" apply-autostart > /dev/null
    if [ -f "$agent" ]; then
        # Loading the agent starts the launcher.
        for try in 1 2 3; do
            launchctl bootstrap "$gui" "$agent" && break
            [ "$try" = 3 ] && exit 1
            sleep 1
        done
        echo "running; at login its agent starts it: $agent"
    else
        open "$app"
        echo "running; \"Start at login\" is off, so nothing starts it at login"
    fi
    echo "installed: $app, the command $bin/tomakast, plugins in $data/plugins    log: ~/Library/Logs/tomakast.log"
    case ":$PATH:" in *":$bin:"*) ;; *) echo "note: $bin is not on your PATH" ;; esac

# Remove what `just install` installed: the launcher's agent, the app, the command and the bundled plugins. The launcher is stopped first. Your settings and data (~/Library/Application Support/tomakast) stay.
[macos]
uninstall:
    #!/usr/bin/env bash
    set -euo pipefail
    unset TOMAKAST_HOME
    app="$HOME/Applications/tomakast.app"
    exe="$app/Contents/MacOS/tomakast"
    bin="$HOME/.local/bin"
    data="$HOME/Library/Application Support/tomakast"
    label=app.tomakast
    if [ -x "$exe" ]; then "$exe" quit 2>/dev/null || true; fi
    launchctl bootout "gui/$(id -u)/$label" 2>/dev/null || true
    rm -f "$HOME/Library/LaunchAgents/$label.plist"
    rm -rf "$app"
    # The command, if it is the one `just install` wrote.
    if grep -qs "tomakast.app/Contents/MacOS/tomakast" "$bin/tomakast"; then rm -f "$bin/tomakast"; fi
    for p in calc weather translator; do rm -rf "$data/plugins/$p"; done
    echo "uninstalled; kept your settings and data ($data)"

# Probe the desktop's GlobalShortcuts portal (Linux): binds Ctrl+Alt+Shift+K/L/U/I under a test app id and asks you to answer KDE's dialogs. Report: $XDG_RUNTIME_DIR/tk-hotkey-probe.txt.
hotkey-probe:
    cargo run -q -p tomakast-platform --example portal_probe

# Ask each of the launcher's location sources once (the OS service, the time zone) and print what plugins would get. The desktop may show its permission dialog.
locate:
    cargo run -q -p tomakast-plugin-host --example locate

# Like `just locate`, with the Wi-Fi lookup too: sends the Wi-Fi networks around (and the IP address) to BeaconDB.
locate-wifi:
    cargo run -q -p tomakast-plugin-host --example locate -- --wifi

# Time the file index and file search over your home folder (prints counts and timings, no file names).
files-bench:
    cargo run -q --release -p tomakast-module-files --example bench

# Everything CI runs: fmt, clippy and tests for the workspace, the guest SDK and the plugins. The dev build, so the timing tests are skipped; CI runs calc's tests optimized for its timing tests, and `just profile=release check` runs every test optimized, the timing tests too.
check: && _sweep
    cargo fmt --check
    {{ cargo }} clippy --workspace --all-targets -- -D warnings
    {{ cargo }} clippy -p tomakast-plugin-host --lib -- -D warnings
    {{ cargo }} clippy -p tomakast-location --all-targets --target aarch64-apple-darwin -- -D warnings
    {{ cargo }} clippy -p tomakast-location --all-targets --target x86_64-pc-windows-gnu -- -D warnings
    {{ cargo }} test {{ profile_flag }} --workspace
    # The guests the host tests built: recorded for `_sweep` (built already, nothing rebuilds).
    for p in calc weather translator kitchen-sink; do \
        CARGO_TARGET_DIR=target/plugins {{ cargo }} build -q {{ profile_flag }} --target wasm32-wasip2 \
            --manifest-path plugins/$p/Cargo.toml; \
    done
    just _guest crates/plugin-sdk
    CARGO_TARGET_DIR=target/plugins {{ cargo }} test --manifest-path crates/plugin-sdk/Cargo.toml
    CARGO_TARGET_DIR=target/plugins cargo fmt --check --manifest-path plugins/kitchen-sink/Cargo.toml
    CARGO_TARGET_DIR=target/plugins {{ cargo }} clippy --manifest-path plugins/kitchen-sink/Cargo.toml --all-targets --target wasm32-wasip2 -- -D warnings
    just _guest plugins/calc
    CARGO_TARGET_DIR=target/plugins {{ cargo }} test {{ profile_flag }} --manifest-path plugins/calc/Cargo.toml
    just _guest plugins/weather
    CARGO_TARGET_DIR=target/plugins {{ cargo }} test --manifest-path plugins/weather/Cargo.toml
    just _guest plugins/translator
    CARGO_TARGET_DIR=target/plugins {{ cargo }} test --manifest-path plugins/translator/Cargo.toml

# fmt and clippy (native and wasm) of a guest crate.
_guest dir:
    CARGO_TARGET_DIR=target/plugins cargo fmt --check --manifest-path {{ dir }}/Cargo.toml
    CARGO_TARGET_DIR=target/plugins {{ cargo }} clippy --manifest-path {{ dir }}/Cargo.toml --all-targets -- -D warnings
    CARGO_TARGET_DIR=target/plugins {{ cargo }} clippy --manifest-path {{ dir }}/Cargo.toml --all-targets --target wasm32-wasip2 -- -D warnings

# Format everything: the workspace and the guest crates.
fmt:
    cargo fmt --all
    for d in crates/plugin-sdk plugins/kitchen-sink plugins/calc plugins/weather plugins/translator; do cargo fmt --manifest-path $d/Cargo.toml; done

# Delete the old builds no task uses any more, at most once a day (see tools/cargo-live.py).
_sweep:
    @{{ if os() == "windows" { "true" } else { "tools/cargo-live.py sweep target" } }}
