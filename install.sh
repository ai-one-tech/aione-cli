#!/usr/bin/env bash
# aione-cli Runner 客户端一键安装脚本。
#
# 发布时托管在 aione-monihub 后端的 RUNNER_INSTALL_SCRIPT_URL 指向的地址下
# （默认文件名 aione-cli-install.sh），由后端生成的安装命令以
# `curl -fsSL <url> | bash -s -- --workspace-id <id> --token <token> --server-url <url>`
# 的形式调用，三个参数均必填。
#
# 职责（design.md D2 + D6）：
#   1. 探测平台（OS/ARCH）
#   2. 一机一 workspace 预检——本机已安装过且 workspace 不一致则直接报错
#      退出，不下载、不写配置、不发起任何网络请求
#   3. 下载对应平台的 aione-cli 二进制
#   4. 调用 `aione-cli runner install` 把 Runner 注册为常驻系统服务并启动
#
# `machine_id` 由二进制首次运行时生成，本脚本不生成、也不直接读写
# config.yaml——一机一 workspace 预检通过已安装的旧二进制的
# `runner precheck` 子命令完成，而不是在 bash 里解析 YAML。

set -euo pipefail

WORKSPACE_ID=""
TOKEN=""
SERVER_URL=""
# 托管二进制产物的基础域名，可通过环境变量覆盖（企业内网镜像场景）。
BASE_URL="${AIONE_CLI_RELEASE_BASE_URL:-http://static.ai-one.org/releases}"
INSTALL_DIR="${HOME}/.aione-cli/bin"
BINARY_PATH="${INSTALL_DIR}/aione-cli"

log() { echo "[aione-cli-install] $*" >&2; }
die() {
  log "ERROR: $*"
  exit 1
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --workspace-id)
      WORKSPACE_ID="$2"
      shift 2
      ;;
    --token)
      TOKEN="$2"
      shift 2
      ;;
    --server-url)
      SERVER_URL="$2"
      shift 2
      ;;
    *)
      die "unknown argument: $1"
      ;;
  esac
done

[[ -n "$WORKSPACE_ID" ]] || die "--workspace-id is required"
[[ -n "$SERVER_URL" ]] || die "--server-url is required"

# ---- 1. 一机一 workspace 预检（在任何下载/写盘之前）----
if [[ -x "$BINARY_PATH" ]]; then
  log "existing aione-cli found at ${BINARY_PATH}; checking workspace consistency"
  if ! "$BINARY_PATH" runner precheck --workspace-id "$WORKSPACE_ID" >/dev/null 2>&1; then
    "$BINARY_PATH" runner precheck --workspace-id "$WORKSPACE_ID" || true
    die "本机已绑定到其他工作空间，请先卸载后再安装（aione-cli service uninstall）"
  fi
  log "workspace matches existing installation; continuing"
fi

# ---- 2. 探测平台 ----
os_name="$(uname -s)"
arch_name="$(uname -m)"
case "$os_name" in
  Linux) platform_os="linux" ;;
  Darwin) platform_os="macos" ;;
  *) die "unsupported OS: $os_name" ;;
esac
case "$arch_name" in
  x86_64 | amd64) platform_arch="x86_64" ;;
  arm64 | aarch64) platform_arch="arm64" ;;
  *) die "unsupported architecture: $arch_name" ;;
esac
if [[ "$platform_os" == "linux" && "$platform_arch" == "arm64" ]]; then
  die "no published aione-cli release for linux/arm64 yet"
fi

asset_name="aione-cli-${platform_os}-${platform_arch}"
download_url="${BASE_URL}/${asset_name}"
log "platform detected: ${platform_os}/${platform_arch} -> ${download_url}"

# ---- 3. 下载二进制 ----
mkdir -p "$INSTALL_DIR"
tmp_binary="$(mktemp "${INSTALL_DIR}/.aione-cli-download.XXXXXX")"
trap 'rm -f "$tmp_binary"' EXIT
log "downloading ${download_url}"
curl -fsSL "$download_url" -o "$tmp_binary" || die "download failed: ${download_url}"
chmod +x "$tmp_binary"
mv "$tmp_binary" "$BINARY_PATH"
trap - EXIT

# ---- 4. 安装为常驻服务并启动 ----
log "installing Runner as a system service"
install_args=(runner install --workspace-id "$WORKSPACE_ID" --server-url "$SERVER_URL" --start)
if [[ -n "$TOKEN" ]]; then
  install_args+=(--token "$TOKEN")
fi
"$BINARY_PATH" "${install_args[@]}"

log "done. aione-cli installed at ${BINARY_PATH}"
