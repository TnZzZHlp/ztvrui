<p align="center">
  <img src="docs/imgs/icon.png" alt="ZTVRUI Logo" width="200"/>
</p>
<h2 align="center">ZTVRUI</h2>
<h3 align="center">ZeroTier One 控制器 WebUI</h3>
<br/>

**当前支持语言：[简体中文](README_CN.md) (zh-CN), [English](README.md) (en)**

## 功能特性

- 网络列表查看、新建网络、二维码扫码加入以及密码 + 网络 ID 双重确认删除
- 网络概览配置：名称、私有/公有类型、MTU、多播限制、广播开关、IPv4/IPv6 分配模式、IP 分配池、路由、DNS 与网络规则编译
- 网络成员管理：手动预授权添加成员、搜索与授权状态筛选、内联重命名、授权/自动分配 IP/桥接开关与成员 IP 编辑
- 根据控制器观测到的对等节点活动显示成员的最后活跃时间（Last Seen）和在线状态。时间记录保存在配置文件旁的 `last_seen.json` 中，重启后仍会保留。
- 内置 简体中文 / English 语言切换、修改凭据验证当前密码并立即失效旧会话，以及 API Key 代理支持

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

## 安装

请先安装 [ZeroTier One](https://www.zerotier.com/download/) 并启动其服务。

### 一键安装（仅支持 Linux x86_64）

```bash
curl -fsSL https://raw.githubusercontent.com/TnZzZHlp/ztvrui/main/install.sh | sudo bash
```

安装脚本会校验发布包，将程序安装到 `/usr/local/bin/ztvrui`，并仅在配置文件不存在时创建 `/etc/ztvrui/config.json`。如果 systemd 正在运行，脚本会设置服务开机自启并启动服务。可在安装脚本的环境中设置 `ZTVRUI_VERSION` 来选择指定的发布标签，而非最新版本。

首次安装后，请运行 `sudo ztvrui reset-password -c /etc/ztvrui/config.json` 设置密码，此前无法登录 WebUI。随后，若使用 systemd，请执行 `sudo systemctl restart ztvrui.service`；否则使用同一个配置文件手动启动 ZTVRUI。一键安装默认监听 http://127.0.0.1:7000。

### 手动安装

从[发布页面](https://github.com/TnZzZHlp/ztvrui/releases/latest)下载并解压发布包，将[示例配置文件](example.config.json)复制为 `config.json` 并按需修改。示例的用户名和密码为 `admin` / `password`，请在启动前设置新密码。

```bash
./ztvrui reset-password -c config.json
./ztvrui -c config.json
```

## 配置

使用 `-c <PATH>` 或 `--config <PATH>` 指定配置文件。如果未指定，ZTVRUI 会按 XDG 规范依次查找并使用第一个存在的文件：

1. 如果 `XDG_CONFIG_HOME` 非空且为绝对路径，查找 `$XDG_CONFIG_HOME/ztvrui/config.json`；否则，在 `HOME` 非空时查找 `$HOME/.config/ztvrui/config.json`。
2. 按顺序查找以冒号分隔的 `$XDG_CONFIG_DIRS` 中各非空绝对路径下的 `ztvrui/config.json`。若变量未设置或为空，系统 XDG 路径默认为 `/etc/xdg/ztvrui/config.json`。
3. Unix 系统下最后回退查找 `/etc/ztvrui/config.json`。

如果找不到配置文件，程序会报错退出，列出已查找的路径，并提示创建配置文件或使用 `--config <PATH>`。

将 `zerotier.auth_token` 留空即可自动查找 ZeroTier 服务令牌。在 Linux 上，ZTVRUI 会依次尝试 `~/.zeroTierOneAuthToken` 和 `/var/lib/zerotier-one/authtoken.secret`。如需指定令牌文件，请将 `auth_token` 留空并将 `zerotier.auth_token_file` 设为可读取的文件路径。非空的 `auth_token` 优先于上述两种方式。

**示例配置文件**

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

可选配置字段：
- `api_keys`：需要让自动化客户端通过 `X-API-Key` 请求 ZeroTier API 代理时，请填入自己生成的密钥：

```bash
curl -H "X-API-Key: your_api_key_for_automation" http://127.0.0.1:7000/ztapi/status
```

- `trusted_proxies`：可选 IP 列表（例如 `["127.0.0.1"]`），用于指定允许读取 `X-Real-IP` / `X-Forwarded-For` 请求头的反向代理地址；未配置时默认仅信任内网/回环代理（设为 `[]` 可完全禁用代理头解析）。
- `jwt_secret`：可选独立 JWT 签名基础密钥（会与当前管理员凭据共同参与派生）；未配置时默认使用 `zerotier.auth_token`。

删除网络时必须验证当前 WebUI 管理员密码并确认完整网络 ID，API key 客户端也不例外。调用 `DELETE /ztapi/controller/network/{networkId}` 时，JSON 请求体必须包含 `password` 和 `confirmation_network_id`；ID 匹配忽略首尾空格和大小写。删除弹窗支持复制、粘贴 ID。确认信息不合法返回 400，密码错误返回 403，多次密码错误沿用现有 IP 封禁策略（429）。删除成员不受影响。

## 重置管理员密码

```bash
ztvrui reset-password
ztvrui reset-password --username new-admin -c /path/to/config.json
ztvrui reset-password --password '<NEW_PASSWORD>' -c /path/to/config.json
```

不传 `--password`（`-p`）时，命令会在终端中提示输入两次密码且不回显；若标准输入被重定向，则只读取一行。建议使用交互输入或标准输入，避免密码出现在进程参数或 Shell 历史记录中。不传 `--username`（`-u`）则保留原用户名。`-c` 可以放在子命令前后，省略时按上述 XDG 路径查找配置。

重置密码时无需读取 ZeroTier 令牌。若 ZTVRUI 正在运行，请重启以加载新凭据。也可以在 WebUI 中验证当前密码后修改凭据，原有会话会立即失效。
