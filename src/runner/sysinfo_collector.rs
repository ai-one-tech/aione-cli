//! 硬件/软件信息采集，填充 Register / Heartbeat payload 的对应字段。
//!
//! 所有字段按 `Option` 处理：任何一项采集失败都不阻塞注册/心跳——服务端
//! 字段本身都是 nullable，缺失时上报 `None` 即可（design.md Risks）。

use std::time::Duration;

use sysinfo::{Networks, System};

/// 一次采集得到的全部字段，直接对应服务端
/// `RunnerRegisterPayload`/`RunnerHeartbeatPayload` 的共同子集。
#[derive(Debug, Clone, Default)]
pub struct CollectedSystemInfo {
    pub computer_name: Option<String>,
    pub os_name: Option<String>,
    pub os_version: Option<String>,
    pub mac_addresses: Option<String>,
    pub internal_ips: Option<String>,
    pub public_ip: Option<String>,
    pub cpu: Option<String>,
    pub memory: Option<String>,
}

/// 默认的公网 IP 回显服务；可通过 `RUNNER_PUBLIC_IP_ECHO_URL` 环境变量覆盖
/// （例如内网环境换成自建回显服务）。
const DEFAULT_PUBLIC_IP_ECHO_URL: &str = "https://api.ipify.org";
const PUBLIC_IP_TIMEOUT: Duration = Duration::from_secs(3);

/// 采集本机硬件/软件信息（不含公网 IP，见 [`probe_public_ip`]）。
/// 内部用 `System`/`Networks` 的一次性快照——调用方按需在 Register/Heartbeat
/// 前各自调用一次，不维护长生命周期的 `System` 实例（这类进程级常驻对象
/// 在长驻 Runner 里容易悄悄持有过期数据）。
pub fn collect_local_system_info() -> CollectedSystemInfo {
    let mut sys = System::new();
    sys.refresh_cpu_all();
    sys.refresh_memory();

    let cpu = cpu_description(&sys);
    let memory = if sys.total_memory() > 0 {
        Some(format_memory(sys.total_memory()))
    } else {
        None
    };

    let networks = Networks::new_with_refreshed_list();
    let (mac_addresses, internal_ips) = network_addresses(&networks);

    CollectedSystemInfo {
        computer_name: System::host_name(),
        os_name: System::name(),
        os_version: System::long_os_version(),
        mac_addresses,
        internal_ips,
        public_ip: None,
        cpu,
        memory,
    }
}

fn cpu_description(sys: &System) -> Option<String> {
    let cpus = sys.cpus();
    let brand = cpus.first().map(|cpu| cpu.brand().trim().to_string());
    match brand {
        Some(brand) if !brand.is_empty() => Some(format!("{brand} x{}", cpus.len())),
        _ if !cpus.is_empty() => Some(format!("{} cores", cpus.len())),
        _ => None,
    }
}

fn format_memory(total_bytes: u64) -> String {
    let gib = total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    format!("{gib:.1} GiB")
}

/// 从网络接口列表提取 MAC 地址（去重、排除全零地址）与内网 IPv4 地址
/// （排除回环 `127.0.0.1`）。两者都以逗号分隔拼成单个字符串，对齐服务端
/// `mac_addresses` / `internal_ips` 字段（均为自由格式 `Option<String>`）。
fn network_addresses(networks: &Networks) -> (Option<String>, Option<String>) {
    let mut macs = Vec::new();
    let mut ips = Vec::new();

    for (_name, data) in networks.iter() {
        let mac = data.mac_address().to_string();
        if mac != "00:00:00:00:00:00" && !macs.contains(&mac) {
            macs.push(mac);
        }
        for ip_network in data.ip_networks() {
            let addr = ip_network.addr;
            if addr.is_ipv4() && !addr.is_loopback() {
                let ip = addr.to_string();
                if !ips.contains(&ip) {
                    ips.push(ip);
                }
            }
        }
    }

    (
        (!macs.is_empty()).then(|| macs.join(",")),
        (!ips.is_empty()).then(|| ips.join(",")),
    )
}

/// 探测公网 IP。失败（网络不可达/超时/非 2xx）时返回 `None`，不传播错误——
/// 这是"锦上添花"字段，不应阻塞 Register/Heartbeat。
pub async fn probe_public_ip(http_client: &reqwest::Client) -> Option<String> {
    let url = std::env::var("RUNNER_PUBLIC_IP_ECHO_URL")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_PUBLIC_IP_ECHO_URL.to_string());

    let response = http_client
        .get(&url)
        .timeout(PUBLIC_IP_TIMEOUT)
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = response.text().await.ok()?;
    let candidate = body.trim();
    (!candidate.is_empty() && candidate.parse::<std::net::IpAddr>().is_ok())
        .then(|| candidate.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_memory_renders_gib_with_one_decimal() {
        assert_eq!(format_memory(8 * 1024 * 1024 * 1024), "8.0 GiB");
    }

    #[test]
    fn collect_local_system_info_never_panics_and_fills_option_fields() {
        // 采集逻辑不应 panic；在任何沙箱/容器环境下字段可能是 None,
        // 这里只断言函数能跑完并返回合法值（不对具体字段内容做假设）。
        let info = collect_local_system_info();
        if let Some(memory) = &info.memory {
            assert!(memory.ends_with("GiB"));
        }
    }
}
