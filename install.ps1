# aione-cli Runner 客户端一键安装脚本（Windows / PowerShell 版）。
#
# 与 install.sh 职责一致（design.md D2 + D6），只是平台探测与服务安装走
# Windows Service Control Manager（见 src/service.rs 的 windows `platform`
# 模块）而不是 systemd：
#   1. 一机一 workspace 预检——复用已安装旧二进制的 `runner precheck` 子命令，
#      不一致直接报错退出，不下载、不写配置、不发起任何网络请求
#   2. 下载对应架构的 aione-cli.exe
#   3. 调用 `aione-cli.exe runner install` 把 Runner 注册为 Windows 服务并启动
#
# 用法（以管理员身份运行 PowerShell，因为注册 Windows 服务需要管理员权限）：
#   .\install.ps1 -WorkspaceId <id> -Token <token> -ServerUrl <url>

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$WorkspaceId,

    [Parameter(Mandatory = $false)]
    [string]$Token,

    [Parameter(Mandatory = $true)]
    [string]$ServerUrl,

    [Parameter(Mandatory = $false)]
    [string]$BaseUrl = $(if ($env:AIONE_CLI_RELEASE_BASE_URL) { $env:AIONE_CLI_RELEASE_BASE_URL } else { "http://static.ai-one.org/releases" })
)

$ErrorActionPreference = "Stop"

function Write-Log {
    param([string]$Message)
    Write-Host "[aione-cli-install] $Message"
}

function Fail {
    param([string]$Message)
    Write-Error "[aione-cli-install] ERROR: $Message"
    exit 1
}

$installDir = Join-Path $env:USERPROFILE ".aione-cli\bin"
$binaryPath = Join-Path $installDir "aione-cli.exe"

# ---- 1. 一机一 workspace 预检（在任何下载/写盘之前） ----
if (Test-Path $binaryPath) {
    Write-Log "existing aione-cli found at $binaryPath; checking workspace consistency"
    & $binaryPath runner precheck --workspace-id $WorkspaceId
    if ($LASTEXITCODE -ne 0) {
        Fail "本机已绑定到其他工作空间，请先卸载后再安装（aione-cli.exe service uninstall）"
    }
    Write-Log "workspace matches existing installation; continuing"
}

# ---- 2. 探测架构（Windows 发布只有 x86_64） ----
$arch = $env:PROCESSOR_ARCHITECTURE
if ($arch -ne "AMD64") {
    Fail "unsupported architecture: $arch (only x86_64/AMD64 is published for Windows)"
}
$assetName = "aione-cli-windows-x86_64.exe"
$downloadUrl = "$BaseUrl/$assetName"
Write-Log "platform detected: windows/x86_64 -> $downloadUrl"

# ---- 3. 下载二进制 ----
New-Item -ItemType Directory -Force -Path $installDir | Out-Null
$tmpBinary = Join-Path $installDir ("aione-cli.download.{0}.exe" -f [guid]::NewGuid())
Write-Log "downloading $downloadUrl"
try {
    Invoke-WebRequest -Uri $downloadUrl -OutFile $tmpBinary -UseBasicParsing
} catch {
    Fail "download failed: $downloadUrl ($_)"
}
Move-Item -Force -Path $tmpBinary -Destination $binaryPath

# ---- 4. 安装为常驻服务并启动 ----
Write-Log "installing Runner as a Windows service"
$installArgs = @("runner", "install", "--workspace-id", $WorkspaceId, "--server-url", $ServerUrl, "--start")
if ($Token) {
    $installArgs += @("--token", $Token)
}
& $binaryPath @installArgs
if ($LASTEXITCODE -ne 0) {
    Fail "aione-cli.exe runner install failed with exit code $LASTEXITCODE"
}

Write-Log "done. aione-cli installed at $binaryPath"
