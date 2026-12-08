#!/usr/bin/env bash
set -euo pipefail

fail() {
    printf 'Error: %s\n' "$1" >&2
    exit 1
}

[[ $(uname -s) == Linux ]] || fail 'This installer only supports Linux.'
case $(uname -m) in
    x86_64|amd64) target=x86_64-unknown-linux-gnu ;;
    *) fail 'Prebuilt ZTVRUI binaries are currently only published for Linux x86_64.' ;;
esac
[[ $EUID -eq 0 ]] || fail 'Re-run this installer with sudo.'

repo=TnZzZHlp/ztvrui
version=${ZTVRUI_VERSION:-}
if [[ -z $version ]]; then
    release=$(curl -fsSL "https://api.github.com/repos/$repo/releases/latest")
    tag_pattern='"tag_name"[[:space:]]*:[[:space:]]*"([^"]+)"'
    [[ $release =~ $tag_pattern ]] || fail 'Could not read the latest GitHub release tag. Set ZTVRUI_VERSION to a release tag.'
    version=${BASH_REMATCH[1]}
fi
[[ $version =~ ^[a-zA-Z0-9._-]+$ ]] || fail 'Invalid release tag.'

work_dir=$(mktemp -d)
config_tmp=
cleanup() {
    rm -rf -- "$work_dir"
    if [[ -n $config_tmp ]]; then
        rm -f -- "$config_tmp"
    fi
}
trap cleanup EXIT

dist=ztvrui-$target
archive=$dist-$version.tar.gz
release_url=https://github.com/$repo/releases/download/$version
curl -fsSL "$release_url/$archive" -o "$work_dir/$archive"
curl -fsSL "$release_url/$archive-sha256sum.txt" -o "$work_dir/$archive-sha256sum.txt"
(
    cd "$work_dir"
    read -r digest filename < "$archive-sha256sum.txt" || fail 'Could not read the release checksum.'
    [[ $digest =~ ^[[:xdigit:]]{64}$ && $filename == "$archive" ]] || fail 'Unexpected release checksum format.'
    printf '%s  %s\n' "$digest" "$archive" | sha256sum -c -
    tar -xzf "$archive" -- "$dist/ztvrui"
)
install -D -m 0755 "$work_dir/$dist/ztvrui" /usr/local/bin/ztvrui

config=/etc/ztvrui/config.json
fresh_config=false
if [[ ! -e $config && ! -L $config ]]; then
    mkdir -p -- "${config%/*}"
    config_tmp=$(mktemp "$config.XXXXXX")
    chmod 0600 "$config_tmp"
    cat > "$config_tmp" <<'EOF'
{
  "info": {
    "username": "admin",
    "password": "!"
  },
  "listen": "127.0.0.1:7000",
  "api_keys": [],
  "zerotier": {
    "auth_token": "",
    "address": "http://127.0.0.1:9993"
  }
}
EOF
    if ln -T -- "$config_tmp" "$config"; then
        fresh_config=true
    elif [[ ! -e $config && ! -L $config ]]; then
        fail "Could not create $config."
    fi
fi

if command -v systemctl >/dev/null && [[ -d /run/systemd/system ]]; then
    cat > "$work_dir/ztvrui.service" <<'EOF'
[Unit]
Description=ZTVRUI ZeroTier One Controller WebUI
After=network.target zerotier-one.service

[Service]
ExecStart=/usr/local/bin/ztvrui -c /etc/ztvrui/config.json
Restart=on-failure

[Install]
WantedBy=multi-user.target
EOF
    install -D -m 0644 "$work_dir/ztvrui.service" /etc/systemd/system/ztvrui.service
    systemctl daemon-reload
    systemctl enable ztvrui.service
    systemctl restart ztvrui.service
    systemd=true
else
    systemd=false
fi

printf 'Installed ZTVRUI %s at /usr/local/bin/ztvrui.\nConfig file: %s\n' "$version" "$config"
if [[ $fresh_config == true ]]; then
    printf 'WebUI login is disabled until you set a password. Run:\n  sudo /usr/local/bin/ztvrui reset-password -c %s\n' "$config"
    if [[ $systemd == true ]]; then
        printf 'Then run:\n  sudo systemctl restart ztvrui.service\n'
    fi
    printf 'The WebUI listens at http://127.0.0.1:7000 by default.\n'
else
    printf 'Existing config was not changed.\n'
fi
if [[ $systemd == false ]]; then
    printf 'No active systemd found. Start ZTVRUI manually:\n  sudo /usr/local/bin/ztvrui -c %s\n' "$config"
fi
