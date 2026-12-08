<p align="center">
  <img src="docs/imgs/icon.png" alt="ZTVRUI Logo" width="200"/>
</p>
<h2 align="center">ZTVRUI</h2>
<h3 align="center">ZeroTier One Controller WebUI</h3>
<br/>

**Now Support Language：[简体中文](README_CN.md) (zh-CN), [English](README.md) (en)**

## Features

- Network list, creation, QR code sharing, and password/ID-protected deletion
- Network overview management: name, privacy, MTU, multicast limit, broadcast, IPv4/IPv6 assignment modes, IP assignment pools, routes, DNS, and flow rules
- Member management: pre-authorize/add members manually, search & status filtering, inline rename, authorization, auto-IP assignment, bridging, and IP editing
- Member Last Seen and online status based on peer activity observed by the controller. Timestamps are saved in `last_seen.json` next to the config and survive restarts.
- Built-in EN / 简体中文 language switcher, credential update with current-password verification & session invalidation, and API key proxy support

## Preview

#### Network Info Page

![Network Detail](docs/imgs/Network%20Detail.png)
<br/>

<details>
<summary>Login Page</summary>

![Login](docs/imgs/Login.png)

</details>

<details>
<summary>Networks Page</summary>

![Networks](docs/imgs/Networks.png)

</details>

<details>
<summary>Network Members Page</summary>

![Network Members](docs/imgs/Network%20Members.png)

</details>

## Installation

Install [ZeroTier One](https://www.zerotier.com/download/) and start its service first.

### One-click install (Linux x86_64 only)

```bash
curl -fsSL https://raw.githubusercontent.com/TnZzZHlp/ztvrui/main/install.sh | sudo bash
```

The installer verifies the release checksum, installs `/usr/local/bin/ztvrui`, and creates `/etc/ztvrui/config.json` only if it does not exist. It enables and starts the service when systemd is active. Set `ZTVRUI_VERSION` in the installer's environment to select a release tag instead of the latest release.

On a fresh install, WebUI login is disabled until you run `sudo ztvrui reset-password -c /etc/ztvrui/config.json`. Then run `sudo systemctl restart ztvrui.service` if using systemd, or start ZTVRUI manually with the same config path. The default address for the one-click install is http://127.0.0.1:7000.

### Manual install

Download and extract a [release](https://github.com/TnZzZHlp/ztvrui/releases/latest), then copy [`example.config.json`](example.config.json) to `config.json` and edit it. The example uses `admin` / `password`; set a new password before starting the server.

```bash
./ztvrui reset-password -c config.json
./ztvrui -c config.json
```

## Configuration

Use `-c <PATH>` or `--config <PATH>` to select a config file explicitly. Without this flag, ZTVRUI looks for the first existing file in XDG order:

1. `$XDG_CONFIG_HOME/ztvrui/config.json` if `XDG_CONFIG_HOME` is non-empty and absolute; otherwise `$HOME/.config/ztvrui/config.json` if `HOME` is set and non-empty.
2. `ztvrui/config.json` under each absolute, non-empty directory in the colon-separated `$XDG_CONFIG_DIRS`. If unset or empty, the system XDG path is `/etc/xdg/ztvrui/config.json`.
3. `/etc/ztvrui/config.json` as the final Unix system fallback.

If no config is found, ZTVRUI exits with an error listing the searched paths and a hint to create the file or pass `--config <PATH>`.

Leave `zerotier.auth_token` empty to auto-discover the ZeroTier service token. On Linux, ZTVRUI tries `~/.zeroTierOneAuthToken` and then `/var/lib/zerotier-one/authtoken.secret`. To use a specific file, leave `auth_token` empty and set `zerotier.auth_token_file` to a readable path. A non-empty `auth_token` takes precedence over both.

**Example configuration**

```json
{
  "info": {
    "username": "admin",
    "password": "$2b$08$L0G551nXjXw78mUANEC31uUXyx2SsEsmYkq7xPsa2umnQ/YSBeYV6"
  },
  "listen": "0.0.0.0:7000",
  "api_keys": [],
  "zerotier": {
    "auth_token": "",
    "address": "http://127.0.0.1:9993"
  }
}
```

Optional configuration fields:
- `api_keys`: Add your own generated keys when automation clients need to request the ZeroTier API proxy with `X-API-Key`:

```bash
curl -H "X-API-Key: your_api_key_for_automation" http://127.0.0.1:7000/ztapi/status
```

- `trusted_proxies`: Optional IP list (e.g. `["127.0.0.1"]`) specifying which reverse proxies are trusted for `X-Real-IP` / `X-Forwarded-For` headers. When omitted, only private/loopback peers are trusted (set `[]` to disable proxy header trust completely).
- `jwt_secret`: Optional dedicated HMAC secret used for signing WebUI JWT tokens (derived with current credentials). When omitted, `zerotier.auth_token` is used as the base secret.

Deleting a network requires the current WebUI administrator password and the full network ID, including for API key clients. Send a JSON body with `password` and `confirmation_network_id` to `DELETE /ztapi/controller/network/{networkId}`; ID confirmation ignores surrounding whitespace and letter case. The deletion dialog supports copying and pasting the ID. Invalid confirmation returns 400, an incorrect password returns 403, and repeated password failures use the existing IP ban policy (429). Member deletion is unchanged.

## Reset the administrator password

```bash
ztvrui reset-password
ztvrui reset-password --username new-admin -c /path/to/config.json
ztvrui reset-password --password '<NEW_PASSWORD>' -c /path/to/config.json
```

Without `--password` (`-p`), the command prompts twice without echoing the password in a terminal. If stdin is redirected, it reads one line instead. Use the prompt or stdin to avoid exposing the password in process arguments or shell history. Omit `--username` (`-u`) to keep the current username. The `-c` flag works before or after the subcommand; if omitted, the normal XDG lookup applies.

The command updates the config without needing access to the ZeroTier token. Restart any running ZTVRUI instance to load the new credentials. You can also change credentials in the WebUI by verifying the current password, which immediately invalidates existing sessions.
