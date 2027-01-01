use jni::objects::{JObject, JString};
use jni::sys::{jboolean, jint, jstring};
use jni::JNIEnv;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::SocketAddr;
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::runtime::Runtime;
use tokio::sync::Semaphore;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceItem {
    pub ip: String,
    pub mac: String,
    pub hostname: String,
    pub vendor: String,
    pub latency_ms: u32,
    pub open_services: String,
    pub is_gateway: bool,
    pub is_blocked: bool,
    pub download_limit_kbps: u32,
    pub upload_limit_kbps: u32,
    pub status_text: String,
}

struct RootControlRule {
    is_blocked: bool,
    down_kbps: u32,
    up_kbps: u32,
}

struct DemoRouterState {
    wifi_password: String,
    devices: Vec<DeviceItem>,
}

fn format_status(is_gateway: bool, is_blocked: bool, down_kbps: u32, up_kbps: u32) -> String {
    if is_gateway {
        "بوابة الراوتر الرئيسية".to_string()
    } else if is_blocked {
        "محظور (مفصول عن الشبكة)".to_string()
    } else if down_kbps > 0 || up_kbps > 0 {
        format!("محدد السرعة ({}↓ / {}↑ Kbps)", down_kbps, up_kbps)
    } else {
        "متصل - سرعة كاملة".to_string()
    }
}

fn root_rules_store() -> &'static Mutex<HashMap<String, RootControlRule>> {
    static STORE: OnceLock<Mutex<HashMap<String, RootControlRule>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn demo_state() -> &'static Mutex<DemoRouterState> {
    static STATE: OnceLock<Mutex<DemoRouterState>> = OnceLock::new();
    STATE.get_or_init(|| {
        let devices = vec![
            DeviceItem {
                ip: "192.168.1.1".to_string(),
                mac: "C0:25:E9:10:00:01".to_string(),
                hostname: "TP-Link-Archer-Gateway".to_string(),
                vendor: "TP-Link".to_string(),
                latency_ms: 2,
                open_services: "HTTP, HTTPS, DNS".to_string(),
                is_gateway: true,
                is_blocked: false,
                download_limit_kbps: 0,
                upload_limit_kbps: 0,
                status_text: format_status(true, false, 0, 0),
            },
            DeviceItem {
                ip: "192.168.1.12".to_string(),
                mac: "60:F2:62:2B:11:90".to_string(),
                hostname: "Tecno-Pova-5".to_string(),
                vendor: "Tecno / Infinix".to_string(),
                latency_ms: 5,
                open_services: "جهاز نشط".to_string(),
                is_gateway: false,
                is_blocked: false,
                download_limit_kbps: 0,
                upload_limit_kbps: 0,
                status_text: format_status(false, false, 0, 0),
            },
            DeviceItem {
                ip: "192.168.1.21".to_string(),
                mac: "70:85:C2:55:19:F4".to_string(),
                hostname: "Smart-TV-LivingRoom".to_string(),
                vendor: "LG Electronics".to_string(),
                latency_ms: 14,
                open_services: "HTTP, DLNA".to_string(),
                is_gateway: false,
                is_blocked: false,
                download_limit_kbps: 2048,
                upload_limit_kbps: 1024,
                status_text: format_status(false, false, 2048, 1024),
            },
        ];
        Mutex::new(DemoRouterState {
            wifi_password: "DemoPassword@2027".to_string(),
            devices,
        })
    })
}

fn runtime() -> Result<&'static Runtime, String> {
    static RT: OnceLock<Result<Runtime, String>> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .map_err(|e| format!("فشل تهيئة محرك الشبكة: {}", e))
    })
    .as_ref()
    .map_err(|e| e.clone())
}

fn build_http_client(timeout_secs: u64) -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .danger_accept_invalid_certs(true)
        .build()
        .map_err(|e| format!("خطأ في تهيئة عميل HTTP: {}", e))
}

fn normalize_gateway_host(gateway: &str) -> String {
    let trimmed = gateway.trim();
    let without_scheme = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .unwrap_or(trimmed);
    let host = without_scheme
        .split('/')
        .next()
        .unwrap_or("192.168.1.1")
        .trim();
    if host.is_empty() {
        "192.168.1.1".to_string()
    } else {
        host.to_string()
    }
}

fn jstr_to_string(env: &mut JNIEnv<'_>, input: &JString<'_>) -> String {
    env.get_string(input).map(Into::into).unwrap_or_default()
}

fn value_to_jstring<'local>(env: &mut JNIEnv<'local>, val: &Value) -> jstring {
    let text = serde_json::to_string(val).unwrap_or_else(|_| {
        r#"{"success":false,"message":"خطأ في تحويل استجابة JSON"}"#.to_string()
    });
    match env.new_string(&text) {
        Ok(s) => s.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

// ============================================================================
// MAC OUI Vendor Lookup Database
// ============================================================================

fn lookup_mac_vendor(mac: &str) -> String {
    let clean: String = mac
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect::<String>()
        .to_uppercase();
    if clean.len() < 6 {
        return "غير محدد (قيود أندرويد)".to_string();
    }
    let prefix = &clean[0..6];
    let vendor = match prefix {
        "A483E7" | "3C22FB" | "F01898" | "ACBC32" | "D0817A" | "28CFE9" | "BC9FEF" => "Apple",
        "F47B5E" | "50B7C3" | "D022BE" | "BC1485" | "8C7712" | "E47CF9" | "244B03" => "Samsung",
        "60F262" | "74D558" | "D463C6" | "88365F" | "4CE676" | "C81451" => "Tecno / Infinix",
        "64CC2E" | "286C07" | "F8A45F" | "7C1DD9" | "ACFC82" | "50EC50" => "Xiaomi",
        "00E0FC" | "4846FB" | "8828B3" | "240995" | "D46AA8" | "70723C" => "Huawei",
        "C025E9" | "50C7BF" | "98DAC4" | "B0BE76" | "E894F6" | "14CC20" => "TP-Link",
        "344B50" | "74A78E" | "9C63ED" | "D0154A" => "ZTE",
        "4C5E0C" | "64D154" | "B869F4" | "DC2C6E" | "E48D8C" | "18FD74" => "MikroTik",
        "94D00D" | "A89CED" | "E8BBA8" | "1C48CE" => "OPPO / Realme",
        "00D9D1" | "F8461C" | "709E29" | "280DFC" => "Sony / PlayStation",
        "7085C2" | "A823FE" | "388C50" | "CC2D8C" => "LG Electronics",
        "B827EB" | "DCA632" | "E45F01" | "2CCF67" => "Raspberry Pi",
        "001B21" | "3C970E" | "843A4B" | "F894C2" => "Intel PC",
        "00E04C" | "525400" | "74DA38" => "Realtek Network",
        "240AC4" | "30AEA4" | "84F3EB" | "A4CF12" => "Smart IoT (ESP)",
        _ => {
            let second = clean.chars().nth(1).unwrap_or('0');
            if matches!(second, '2' | '6' | 'A' | 'E') {
                "هاتف حديث (MAC عشوائي خاص)"
            } else {
                "جهاز شبكة"
            }
        }
    };
    vendor.to_string()
}

// ============================================================================
// Root (su / Magisk / KernelSU) Helpers
// ============================================================================

fn run_su_command(cmd: &str) -> Result<String, String> {
    let output = Command::new("su")
        .arg("-c")
        .arg(cmd)
        .output()
        .map_err(|e| format!("لا يتوفر أمر الروت (su) على هذا الجهاز: {}", e))?;

    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            "تم رفض صلاحية الروت (Magisk / KernelSU)".to_string()
        } else {
            format!("خطأ صلاحية الروت: {}", stderr)
        })
    }
}

fn has_root_access() -> bool {
    run_su_command("id")
        .map(|out| out.contains("uid=0"))
        .unwrap_or(false)
}

fn unescape_xml_entities(input: &str) -> String {
    input
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&apos;", "'")
}

fn read_saved_wifi_password_via_root(target_ssid: &str) -> Result<(String, String), String> {
    let xml = run_su_command(
        "cat /data/misc/apexdata/com.android.wifi/WifiConfigStore.xml 2>/dev/null || \
         cat /data/misc/wifi/WifiConfigStore.xml 2>/dev/null",
    )?;

    if xml.trim().is_empty() {
        return Err("لم يتم العثور على ملف WifiConfigStore.xml".to_string());
    }

    let clean_target = target_ssid.trim().trim_matches('"');
    let mut fallback_first: Option<(String, String)> = None;

    for block in xml.split("<WifiConfiguration>") {
        let mut ssid_val = String::new();
        let mut psk_val = String::new();

        for line in block.lines() {
            let trimmed = line.trim();
            if trimmed.contains("name=\"SSID\"") && trimmed.contains("</string>") {
                if let (Some(start), Some(end)) = (trimmed.find('>'), trimmed.rfind("</string>")) {
                    if end > start + 1 {
                        let raw = unescape_xml_entities(&trimmed[start + 1..end]);
                        ssid_val = raw.trim_matches('"').to_string();
                    }
                }
            } else if trimmed.contains("name=\"PreSharedKey\"") && trimmed.contains("</string>") {
                if let (Some(start), Some(end)) = (trimmed.find('>'), trimmed.rfind("</string>")) {
                    if end > start + 1 {
                        let raw = unescape_xml_entities(&trimmed[start + 1..end]);
                        psk_val = raw.trim_matches('"').to_string();
                    }
                }
            } else if trimmed.contains("name=\"WEPKeys\"") && psk_val.is_empty() && trimmed.contains("</string>") {
                if let (Some(start), Some(end)) = (trimmed.find('>'), trimmed.rfind("</string>")) {
                    if end > start + 1 {
                        let raw = unescape_xml_entities(&trimmed[start + 1..end]);
                        psk_val = raw.trim_matches('"').to_string();
                    }
                }
            }
        }

        if !ssid_val.is_empty() {
            let pass_display = if psk_val.is_empty() {
                "شبكة مفتوحة (بدون كلمة مرور)".to_string()
            } else {
                psk_val
            };

            if !clean_target.is_empty() && ssid_val.eq_ignore_ascii_case(clean_target) {
                return Ok((ssid_val, pass_display));
            }
            if fallback_first.is_none() {
                fallback_first = Some((ssid_val, pass_display));
            }
        }
    }

    if let Some(found) = fallback_first {
        Ok(found)
    } else {
        Err("لا توجد شبكات واي فاي محفوظة في ملف النظام".to_string())
    }
}

fn read_neighbor_mac_table(try_root: bool) -> HashMap<String, String> {
    let mut map = HashMap::new();

    let parse_arp_or_neigh = |text: &str, out: &mut HashMap<String, String>| {
        for line in text.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if let Some(pos) = parts.iter().position(|p| *p == "lladdr") {
                if let (Some(ip), Some(mac)) = (parts.first(), parts.get(pos + 1)) {
                    if mac.contains(':') && *mac != "00:00:00:00:00:00" {
                        out.insert(ip.to_string(), mac.to_uppercase());
                    }
                }
            } else if parts.len() >= 4 && parts[3].contains(':') && parts[3] != "00:00:00:00:00:00" {
                out.insert(parts[0].to_string(), parts[3].to_uppercase());
            }
        }
    };

    if let Ok(arp_text) = fs::read_to_string("/proc/net/arp") {
        parse_arp_or_neigh(&arp_text, &mut map);
    }

    if map.is_empty() && try_root {
        if let Ok(out) = run_su_command("ip -4 neigh show 2>/dev/null; cat /proc/net/arp 2>/dev/null") {
            parse_arp_or_neigh(&out, &mut map);
        }
    }

    map
}

fn apply_root_traffic_control(ip: &str, mac: &str, block: Option<bool>, speed: Option<(u32, u32)>) -> Result<String, String> {
    let clean_ip: String = ip.chars().filter(|c| c.is_ascii_digit() || *c == '.').collect();
    if clean_ip.is_empty() {
        return Err("عنوان IP غير صالح".to_string());
    }
    if !has_root_access() {
        return Err("هذا الوضع يتطلب صلاحيات الروت (Magisk / KernelSU) على الهاتف".to_string());
    }

    let mut is_blocked = false;
    let mut down_kbps = 0u32;
    let mut up_kbps = 0u32;

    if let Ok(mut store) = root_rules_store().lock() {
        let entry = store.entry(clean_ip.clone()).or_insert(RootControlRule {
            is_blocked: false,
            down_kbps: 0,
            up_kbps: 0,
        });
        if let Some(b) = block {
            entry.is_blocked = b;
        }
        if let Some((d, u)) = speed {
            entry.down_kbps = d;
            entry.up_kbps = u;
        }
        is_blocked = entry.is_blocked;
        down_kbps = entry.down_kbps;
        up_kbps = entry.up_kbps;
    }

    let clean_mac: String = mac
        .chars()
        .filter(|c| c.is_ascii_hexdigit() || *c == ':')
        .collect();

    let mut script = format!(
        "sysctl -w net.ipv4.ip_forward=1 >/dev/null 2>&1 || true; \
         iptables -D FORWARD -s {ip} -j DROP 2>/dev/null || true; \
         iptables -D FORWARD -d {ip} -j DROP 2>/dev/null || true; ",
        ip = clean_ip
    );

    if clean_mac.len() == 17 {
        script.push_str(&format!(
            "iptables -D FORWARD -m mac --mac-source {} -j DROP 2>/dev/null || true; ",
            clean_mac
        ));
    }

    if is_blocked {
        script.push_str(&format!(
            "iptables -I FORWARD 1 -s {ip} -j DROP && iptables -I FORWARD 1 -d {ip} -j DROP",
            ip = clean_ip
        ));
        run_su_command(&script)?;
        return Ok(format!("(روت مباشر) تم تطبيق حظر التوجيه للجهاز {}", clean_ip));
    }

    if down_kbps > 0 || up_kbps > 0 {
        let pkt_per_sec = ((down_kbps.max(64)) / 12).max(5);
        script.push_str(&format!(
            "iptables -I FORWARD 1 -d {ip} -m limit --limit {pps}/sec --limit-burst {pps} -j ACCEPT 2>/dev/null || true",
            ip = clean_ip,
            pps = pkt_per_sec
        ));
        run_su_command(&script)?;
        return Ok(format!(
            "(روت مباشر) تم ضبط تقييد معدل الحزم للجهاز {} ({}↓ / {}↑ Kbps)",
            clean_ip, down_kbps, up_kbps
        ));
    }

    run_su_command(&script)?;
    Ok(format!("(روت مباشر) تمت استعادة الاتصال الكامل للجهاز {}", clean_ip))
}

// ============================================================================
// Pure-Rust Multi-Protocol Network Discovery (TCP + RTT + NetBIOS + HTTP Title)
// ============================================================================

struct HostProbeResult {
    ip: String,
    latency_ms: u32,
    open_services: Vec<&'static str>,
    nbns_name: Option<String>,
    http_banner: Option<String>,
}

async fn probe_tcp_port(ip: &str, port: u16, timeout_ms: u64) -> Option<(bool, u32)> {
    let addr: SocketAddr = format!("{}:{}", ip, port).parse().ok()?;
    let start = Instant::now();
    match tokio::time::timeout(Duration::from_millis(timeout_ms), TcpStream::connect(addr)).await {
        Ok(Ok(_stream)) => {
            let ms = (start.elapsed().as_millis() as u32).max(1);
            Some((true, ms))
        }
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
            let ms = (start.elapsed().as_millis() as u32).max(1);
            Some((false, ms))
        }
        _ => None,
    }
}

async fn query_netbios_hostname(ip: &str) -> Option<String> {
    let target: SocketAddr = format!("{}:137", ip).parse().ok()?;
    let sock = UdpSocket::bind("0.0.0.0:0").await.ok()?;

    let packet: [u8; 50] = [
        0x13, 0x37, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x20, 0x43, 0x4b, 0x41, 0x41, 0x41, 0x41, 0x41, 0x41, 0x41, 0x41, 0x41,
        0x41, 0x41, 0x41, 0x41, 0x41, 0x41, 0x41, 0x41, 0x41, 0x41, 0x41, 0x41,
        0x41, 0x41, 0x41, 0x41, 0x41, 0x41, 0x41, 0x41, 0x41, 0x00,
        0x00, 0x21, 0x00, 0x01,
    ];

    sock.send_to(&packet, target).await.ok()?;
    let mut buf = [0u8; 512];
    let (len, _) = tokio::time::timeout(Duration::from_millis(260), sock.recv_from(&mut buf))
        .await
        .ok()?
        .ok()?;

    if len < 57 {
        return None;
    }
    let num_names = buf[56] as usize;
    let mut offset = 57;
    for _ in 0..num_names {
        if offset + 18 > len {
            break;
        }
        let name_bytes = &buf[offset..offset + 15];
        let suffix = buf[offset + 15];
        let flags = u16::from_be_bytes([buf[offset + 16], buf[offset + 17]]);
        let is_group = (flags & 0x8000) != 0;
        if !is_group && (suffix == 0x00 || suffix == 0x20) {
            let name = String::from_utf8_lossy(name_bytes).trim().to_string();
            if !name.is_empty() && name.chars().all(|c| !c.is_control()) {
                return Some(name);
            }
        }
        offset += 18;
    }
    None
}

async fn fetch_http_title(ip: &str, port: u16) -> Option<String> {
    let addr: SocketAddr = format!("{}:{}", ip, port).parse().ok()?;
    let mut stream = tokio::time::timeout(Duration::from_millis(450), TcpStream::connect(addr))
        .await
        .ok()?
        .ok()?;

    let req = format!(
        "GET / HTTP/1.0\r\nHost: {}\r\nUser-Agent: RustNetManager/2.0\r\nConnection: close\r\n\r\n",
        ip
    );
    tokio::time::timeout(Duration::from_millis(300), stream.write_all(req.as_bytes()))
        .await
        .ok()?
        .ok()?;

    let mut buf = vec![0u8; 4096];
    let n = tokio::time::timeout(Duration::from_millis(450), stream.read(&mut buf))
        .await
        .ok()?
        .ok()?;
    if n == 0 {
        return None;
    }

    let text = String::from_utf8_lossy(&buf[..n]);
    let lower = text.to_lowercase();

    if let Some(t_start) = lower.find("<title>") {
        if let Some(t_end_rel) = lower[t_start + 7..].find("</title>") {
            let raw_title = text[t_start + 7..t_start + 7 + t_end_rel].trim();
            let clean: String = raw_title
                .lines()
                .map(str::trim)
                .collect::<Vec<_>>()
                .join(" ");
            if !clean.is_empty() && clean.len() <= 48 && !clean.contains("404") && !clean.contains("301") {
                return Some(clean);
            }
        }
    }

    for line in text.lines().take(15) {
        if line.to_ascii_lowercase().starts_with("server:") {
            let srv = line[7..].trim();
            if !srv.is_empty() && srv.len() <= 40 {
                return Some(srv.to_string());
            }
        }
    }
    None
}

async fn inspect_single_host(ip: String, is_gw: bool) -> Option<HostProbeResult> {
    let (p80, p443, p53, p22, p445, p8080, p62078, p554) = tokio::join!(
        probe_tcp_port(&ip, 80, 320),
        probe_tcp_port(&ip, 443, 320),
        probe_tcp_port(&ip, 53, 280),
        probe_tcp_port(&ip, 22, 260),
        probe_tcp_port(&ip, 445, 260),
        probe_tcp_port(&ip, 8080, 260),
        probe_tcp_port(&ip, 62078, 260),
        probe_tcp_port(&ip, 554, 240)
    );

    let probes = [
        (p80, "HTTP"),
        (p443, "HTTPS"),
        (p53, "DNS"),
        (p22, "SSH"),
        (p445, "SMB/PC"),
        (p8080, "Web-8080"),
        (p62078, "iPhone-Sync"),
        (p554, "RTSP/Cam"),
    ];

    let mut alive = is_gw;
    let mut best_latency = 9999u32;
    let mut open_services = Vec::new();
    let mut has_http_80 = false;
    let mut has_http_8080 = false;

    for (res, label) in probes {
        if let Some((is_open, ms)) = res {
            alive = true;
            if ms < best_latency {
                best_latency = ms;
            }
            if is_open {
                open_services.push(label);
                if label == "HTTP" {
                    has_http_80 = true;
                } else if label == "Web-8080" {
                    has_http_8080 = true;
                }
            }
        }
    }

    if !alive {
        return None;
    }

    if best_latency == 9999 {
        best_latency = 4;
    }

    let (nbns_name, http_banner) = tokio::join!(
        query_netbios_hostname(&ip),
        async {
            if has_http_80 {
                fetch_http_title(&ip, 80).await
            } else if has_http_8080 {
                fetch_http_title(&ip, 8080).await
            } else {
                None
            }
        }
    );

    Some(HostProbeResult {
        ip,
        latency_ms: best_latency,
        open_services,
        nbns_name,
        http_banner,
    })
}

async fn detect_router_fingerprint(gateway_host: &str) -> String {
    if let Some(title) = fetch_http_title(gateway_host, 80).await {
        return title;
    }
    if let Some(title) = fetch_http_title(gateway_host, 8080).await {
        return title;
    }
    format!("بوابة الشبكة ({})", gateway_host)
}

async fn scan_live_subnet(gateway_host: &str, use_root: bool) -> Result<Value, String> {
    let parts: Vec<&str> = gateway_host.split('.').collect();
    let prefix = if parts.len() == 4 {
        format!("{}.{}.{}.", parts[0], parts[1], parts[2])
    } else {
        "192.168.1.".to_string()
    };

    let semaphore = Arc::new(Semaphore::new(64));
    let mut handles = Vec::with_capacity(254);

    for host_num in 1..=254u16 {
        let ip = format!("{}{}", prefix, host_num);
        let sem = Arc::clone(&semaphore);
        let is_gw = ip == gateway_host;
        handles.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await.ok()?;
            inspect_single_host(ip, is_gw).await
        }));
    }

    let mut probed_hosts = Vec::new();
    for h in handles {
        if let Ok(Some(res)) = h.await {
            probed_hosts.push(res);
        }
    }

    let root_ok = use_root && has_root_access();
    let mac_map = read_neighbor_mac_table(root_ok);

    let seen_ips: HashSet<String> = probed_hosts.iter().map(|h| h.ip.clone()).collect();
    for (arp_ip, _arp_mac) in &mac_map {
        if arp_ip.starts_with(&prefix) && !seen_ips.contains(arp_ip) {
            probed_hosts.push(HostProbeResult {
                ip: arp_ip.clone(),
                latency_ms: 8,
                open_services: Vec::new(),
                nbns_name: None,
                http_banner: None,
            });
        }
    }

    probed_hosts.sort_by_key(|h| {
        h.ip.split('.')
            .last()
            .and_then(|n| n.parse::<u16>().ok())
            .unwrap_or(999)
    });

    let root_rules = root_rules_store()
        .lock()
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), (v.is_blocked, v.down_kbps, v.up_kbps)))
                .collect::<HashMap<_, _>>()
        })
        .unwrap_or_default();

    let mut devices = Vec::with_capacity(probed_hosts.len());
    for host in probed_hosts {
        let is_gw = host.ip == gateway_host;
        let mac = mac_map
            .get(&host.ip)
            .cloned()
            .unwrap_or_else(|| "محمي بأمان أندرويد 10+ (يظهر بالروت أو الراوتر)".to_string());

        let mut vendor = if mac.contains(':') {
            lookup_mac_vendor(&mac)
        } else if host.open_services.contains(&"iPhone-Sync") {
            "Apple (iPhone / iPad)".to_string()
        } else {
            "جهاز متصل بالشبكة".to_string()
        };

        let hostname = if let Some(nb) = host.nbns_name {
            nb
        } else if let Some(banner) = host.http_banner {
            if is_gw {
                vendor = banner.clone();
                format!("الراوتر ({})", banner)
            } else {
                banner
            }
        } else if is_gw {
            "بوابة الراوتر الرئيسية (Gateway)".to_string()
        } else if host.open_services.contains(&"iPhone-Sync") {
            format!("جهاز Apple ({})", host.ip)
        } else if host.open_services.contains(&"SMB/PC") {
            format!("جهاز كمبيوتر ({})", host.ip)
        } else {
            format!("جهاز نشط ({})", host.ip)
        };

        let services_str = if host.open_services.is_empty() {
            "متصل بالواي فاي".to_string()
        } else {
            host.open_services.join(", ")
        };

        let (is_blocked, down_kbps, up_kbps) = root_rules
            .get(&host.ip)
            .copied()
            .unwrap_or((false, 0, 0));

        devices.push(DeviceItem {
            ip: host.ip,
            mac,
            hostname,
            vendor,
            latency_ms: host.latency_ms,
            open_services: services_str,
            is_gateway: is_gw,
            is_blocked,
            download_limit_kbps: down_kbps,
            upload_limit_kbps: up_kbps,
            status_text: format_status(is_gw, is_blocked, down_kbps, up_kbps),
        });
    }

    Ok(json!({
        "success": true,
        "root_active": root_ok,
        "message": format!("اكتشف محرك Rust عدد {} أجهزة نشطة فعلياً على الشبكة", devices.len()),
        "devices": devices
    }))
}

// ============================================================================
// Wi-Fi QR Code String Decoder (WIFI:S:MySSID;T:WPA;P:MyPassword;;)
// ============================================================================

fn parse_wifi_qr_string(raw: &str) -> Result<(String, String, String), String> {
    let trimmed = raw.trim();
    let body = trimmed
        .strip_prefix("WIFI:")
        .or_else(|| trimmed.strip_prefix("wifi:"))
        .ok_or_else(|| "النص لا يبدأ بصيغة باركود الواي فاي (WIFI:S:...;P:...;;)".to_string())?;

    let mut ssid = String::new();
    let mut pass = String::new();
    let mut auth = "WPA2".to_string();

    let mut token = String::new();
    let mut escaped = false;
    let mut parts = Vec::new();

    for ch in body.chars() {
        if escaped {
            token.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == ';' {
            if !token.is_empty() {
                parts.push(token.clone());
                token.clear();
            }
        } else {
            token.push(ch);
        }
    }
    if !token.is_empty() {
        parts.push(token);
    }

    for p in parts {
        if let Some(s) = p.strip_prefix("S:") {
            ssid = s.to_string();
        } else if let Some(pw) = p.strip_prefix("P:") {
            pass = pw.to_string();
        } else if let Some(t) = p.strip_prefix("T:") {
            auth = t.to_string();
        }
    }

    if ssid.is_empty() && pass.is_empty() {
        return Err("تعذر استخراج اسم الشبكة أو كلمة المرور من النص المدخل".to_string());
    }

    Ok((
        ssid,
        if pass.is_empty() {
            "شبكة مفتوحة".to_string()
        } else {
            pass
        },
        auth,
    ))
}

// ============================================================================
// MikroTik RouterOS v7 REST API Helpers
// ============================================================================

async fn mikrotik_base_url(
    client: &Client,
    host: &str,
    user: &str,
    pass: &str,
) -> Result<String, String> {
    for scheme in ["http", "https"] {
        let base = format!("{}://{}/rest", scheme, host);
        let test_url = format!("{}/system/resource", base);
        if let Ok(resp) = client
            .get(&test_url)
            .basic_auth(user, Some(pass))
            .send()
            .await
        {
            if resp.status().is_success() {
                return Ok(base);
            } else if resp.status().as_u16() == 401 {
                return Err("اسم مستخدم أو كلمة مرور الراوتر غير صحيحة".to_string());
            }
        }
    }
    Err(format!(
        "تعذر الوصول إلى واجهة RouterOS REST على {} (تأكد أن الراوتر MikroTik v7+)",
        host
    ))
}

async fn mikrotik_connect(host: &str, user: &str, pass: &str) -> Result<Value, String> {
    let client = build_http_client(7)?;
    let base = mikrotik_base_url(&client, host, user, pass).await?;
    let resp: Value = client
        .get(format!("{}/system/resource", base))
        .basic_auth(user, Some(pass))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;

    let board = resp["board-name"].as_str().unwrap_or("MikroTik");
    let version = resp["version"].as_str().unwrap_or("v7");
    Ok(json!({
        "success": true,
        "message": format!("متصل بنجاح براوتر {} (RouterOS {})", board, version),
        "router_model": format!("{} ({})", board, version)
    }))
}

async fn mikrotik_wifi_details(
    host: &str,
    user: &str,
    pass: &str,
    local_ssid: &str,
) -> Result<Value, String> {
    let client = build_http_client(7)?;
    let base = mikrotik_base_url(&client, host, user, pass).await?;

    if let Ok(resp) = client
        .get(format!("{}/interface/wifi", base))
        .basic_auth(user, Some(pass))
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(arr) = resp.json::<Vec<Value>>().await {
                if let Some(first) = arr.first() {
                    let ssid = first["configuration.ssid"]
                        .as_str()
                        .or_else(|| first["ssid"].as_str())
                        .unwrap_or(if local_ssid.is_empty() { "MikroTik_WiFi" } else { local_ssid });
                    let passphrase = first["security.passphrase"]
                        .as_str()
                        .or_else(|| first["passphrase"].as_str())
                        .unwrap_or("غير متاح أو شبكة مفتوحة");
                    return Ok(json!({
                        "success": true,
                        "ssid": ssid,
                        "password": passphrase,
                        "security": "WPA2/WPA3-PSK (MikroTik REST)",
                        "gateway_ip": host,
                        "source": "mikrotik_api",
                        "note": "تم الجلب مباشرة من راوتر MikroTik"
                    }));
                }
            }
        }
    }

    let wl_resp = client
        .get(format!("{}/interface/wireless", base))
        .basic_auth(user, Some(pass))
        .send()
        .await
        .map_err(|e| e.to_string())?;

    let mut ssid = if local_ssid.is_empty() {
        "MikroTik".to_string()
    } else {
        local_ssid.to_string()
    };
    let mut profile_name = "default".to_string();

    if wl_resp.status().is_success() {
        if let Ok(arr) = wl_resp.json::<Vec<Value>>().await {
            if let Some(first) = arr.first() {
                if let Some(s) = first["ssid"].as_str() {
                    ssid = s.to_string();
                }
                if let Some(p) = first["security-profile"].as_str() {
                    profile_name = p.to_string();
                }
            }
        }
    }

    let mut wifi_pass = "غير محدد".to_string();
    if let Ok(sec_resp) = client
        .get(format!("{}/interface/wireless/security-profiles", base))
        .basic_auth(user, Some(pass))
        .send()
        .await
    {
        if let Ok(profiles) = sec_resp.json::<Vec<Value>>().await {
            for prof in profiles {
                if prof["name"].as_str() == Some(profile_name.as_str()) {
                    if let Some(k) = prof["wpa2-pre-shared-key"]
                        .as_str()
                        .or_else(|| prof["wpa-pre-shared-key"].as_str())
                    {
                        if !k.is_empty() {
                            wifi_pass = k.to_string();
                        }
                    }
                }
            }
        }
    }

    Ok(json!({
        "success": true,
        "ssid": ssid,
        "password": wifi_pass,
        "security": "WPA2-PSK",
        "gateway_ip": host,
        "source": "mikrotik_api",
        "note": "تم الجلب من إعدادات MikroTik Wireless"
    }))
}

fn parse_mikrotik_limit_kbps(max_limit: &str) -> (u32, u32) {
    let mut parts = max_limit.split('/');
    let up_raw = parts.next().unwrap_or("0").trim();
    let down_raw = parts.next().unwrap_or("0").trim();

    let parse_one = |s: &str| -> u32 {
        if let Some(k) = s.strip_suffix('k').or_else(|| s.strip_suffix('K')) {
            k.parse::<u32>().unwrap_or(0)
        } else if let Some(m) = s.strip_suffix('M').or_else(|| s.strip_suffix('m')) {
            m.parse::<u32>().unwrap_or(0) * 1024
        } else {
            s.parse::<u64>().map(|bps| (bps / 1000) as u32).unwrap_or(0)
        }
    };

    (parse_one(down_raw), parse_one(up_raw))
}

async fn mikrotik_list_devices(host: &str, user: &str, pass: &str) -> Result<Value, String> {
    let client = build_http_client(8)?;
    let base = mikrotik_base_url(&client, host, user, pass).await?;

    let mut blocked_macs: HashSet<String> = HashSet::new();
    if let Ok(fw_resp) = client
        .get(format!("{}/ip/firewall/filter", base))
        .basic_auth(user, Some(pass))
        .send()
        .await
    {
        if let Ok(rules) = fw_resp.json::<Vec<Value>>().await {
            for r in rules {
                if r["comment"].as_str() == Some("NetManagerBlock")
                    && r["disabled"].as_str() != Some("true")
                {
                    if let Some(mac) = r["src-mac-address"].as_str() {
                        blocked_macs.insert(mac.to_uppercase());
                    }
                }
            }
        }
    }

    let mut speed_limits: HashMap<String, (u32, u32)> = HashMap::new();
    if let Ok(q_resp) = client
        .get(format!("{}/queue/simple", base))
        .basic_auth(user, Some(pass))
        .send()
        .await
    {
        if let Ok(queues) = q_resp.json::<Vec<Value>>().await {
            for q in queues {
                if let Some(name) = q["name"].as_str() {
                    if let Some(ip) = name.strip_prefix("netmgr_") {
                        let max_lim = q["max-limit"].as_str().unwrap_or("0/0");
                        speed_limits.insert(ip.to_string(), parse_mikrotik_limit_kbps(max_lim));
                    }
                }
            }
        }
    }

    let leases: Vec<Value> = client
        .get(format!("{}/ip/dhcp-server/lease", base))
        .basic_auth(user, Some(pass))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;

    let mut devices = Vec::new();
    for l in leases {
        let ip = l["address"].as_str().unwrap_or("").to_string();
        if ip.is_empty() {
            continue;
        }
        let mac = l["mac-address"].as_str().unwrap_or("00:00:00:00:00:00").to_uppercase();
        let hostname = l["host-name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("جهاز متصل")
            .to_string();

        let is_blocked = blocked_macs.contains(&mac);
        let (down_kbps, up_kbps) = speed_limits.get(&ip).copied().unwrap_or((0, 0));
        let vendor = lookup_mac_vendor(&mac);

        devices.push(DeviceItem {
            ip: ip.clone(),
            mac,
            hostname,
            vendor,
            latency_ms: 3,
            open_services: "DHCP Active".to_string(),
            is_gateway: ip == host,
            is_blocked,
            download_limit_kbps: down_kbps,
            upload_limit_kbps: up_kbps,
            status_text: format_status(ip == host, is_blocked, down_kbps, up_kbps),
        });
    }

    Ok(json!({
        "success": true,
        "message": format!("تم جلب {} جهاز من راوتر MikroTik", devices.len()),
        "devices": devices
    }))
}

async fn mikrotik_toggle_block(
    host: &str,
    user: &str,
    pass: &str,
    mac: &str,
    block: bool,
) -> Result<Value, String> {
    let client = build_http_client(8)?;
    let base = mikrotik_base_url(&client, host, user, pass).await?;
    let target_mac = mac.trim().to_uppercase();

    if !target_mac.contains(':') {
        return Err("عنوان MAC غير صالح للحظر في MikroTik".to_string());
    }

    if let Ok(fw_resp) = client
        .get(format!("{}/ip/firewall/filter", base))
        .basic_auth(user, Some(pass))
        .send()
        .await
    {
        if let Ok(rules) = fw_resp.json::<Vec<Value>>().await {
            for r in rules {
                let rule_mac = r["src-mac-address"].as_str().unwrap_or("").to_uppercase();
                if r["comment"].as_str() == Some("NetManagerBlock") && rule_mac == target_mac {
                    if let Some(id) = r[".id"].as_str() {
                        let _ = client
                            .delete(format!("{}/ip/firewall/filter/{}", base, id))
                            .basic_auth(user, Some(pass))
                            .send()
                            .await;
                    }
                }
            }
        }
    }

    if block {
        let payload = json!({
            "chain": "forward",
            "src-mac-address": target_mac,
            "action": "drop",
            "comment": "NetManagerBlock"
        });
        let resp = client
            .put(format!("{}/ip/firewall/filter", base))
            .basic_auth(user, Some(pass))
            .json(&payload)
            .send()
            .await
            .map_err(|e| e.to_string())?;

        if !resp.status().is_success() {
            return Err(format!("رفض الراوتر إضافة قاعدة الحظر: {}", resp.status()));
        }
        Ok(json!({
            "success": true,
            "message": format!("تم فصل الإنترنت عن الجهاز ({}) بنجاح", target_mac)
        }))
    } else {
        Ok(json!({
            "success": true,
            "message": format!("تم إلغاء حظر الجهاز ({}) وإعادة الإنترنت", target_mac)
        }))
    }
}

async fn mikrotik_set_speed(
    host: &str,
    user: &str,
    pass: &str,
    ip: &str,
    down_kbps: u32,
    up_kbps: u32,
) -> Result<Value, String> {
    let client = build_http_client(8)?;
    let base = mikrotik_base_url(&client, host, user, pass).await?;
    let queue_name = format!("netmgr_{}", ip.trim());

    if let Ok(q_resp) = client
        .get(format!("{}/queue/simple", base))
        .basic_auth(user, Some(pass))
        .send()
        .await
    {
        if let Ok(queues) = q_resp.json::<Vec<Value>>().await {
            for q in queues {
                if q["name"].as_str() == Some(queue_name.as_str()) {
                    if let Some(id) = q[".id"].as_str() {
                        let _ = client
                            .delete(format!("{}/queue/simple/{}", base, id))
                            .basic_auth(user, Some(pass))
                            .send()
                            .await;
                    }
                }
            }
        }
    }

    if down_kbps > 0 || up_kbps > 0 {
        let safe_down = down_kbps.max(64);
        let safe_up = up_kbps.max(64);
        let payload = json!({
            "name": queue_name,
            "target": format!("{}/32", ip.trim()),
            "max-limit": format!("{}k/{}k", safe_up, safe_down),
            "comment": "NetManagerQoS"
        });
        let resp = client
            .put(format!("{}/queue/simple", base))
            .basic_auth(user, Some(pass))
            .json(&payload)
            .send()
            .await
            .map_err(|e| e.to_string())?;

        if !resp.status().is_success() {
            return Err(format!("تعذر تطبيق تحديد السرعة على الراوتر: {}", resp.status()));
        }
        Ok(json!({
            "success": true,
            "message": format!("تم تحديد سرعة {} إلى {}↓ / {}↑ Kbps", ip, safe_down, safe_up)
        }))
    } else {
        Ok(json!({
            "success": true,
            "message": format!("تم إلغاء تحديد السرعة عن {} وإعادة السرعة الكاملة", ip)
        }))
    }
}

// ============================================================================
// OpenWrt ubus JSON-RPC Helpers
// ============================================================================

async fn ubus_call(
    client: &Client,
    host: &str,
    session: &str,
    object: &str,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let url = format!("http://{}/ubus", host);
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "call",
        "params": [session, object, method, params]
    });

    let resp: Value = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("تعذر الاتصال بواجهة OpenWrt ubus: {}", e))?
        .json()
        .await
        .map_err(|e| format!("استجابة غير صالحة من OpenWrt: {}", e))?;

    if let Some(err) = resp.get("error") {
        return Err(format!("خطأ صلاحيات ubus: {}", err));
    }

    let result = resp
        .get("result")
        .and_then(|r| r.as_array())
        .ok_or_else(|| "حقل result غير موجود في استجابة ubus".to_string())?;

    let code = result.first().and_then(|c| c.as_i64()).unwrap_or(-1);
    if code != 0 {
        return Err(format!("رفض نظام OpenWrt العملية (رمز الحالة {})", code));
    }

    Ok(result.get(1).cloned().unwrap_or(json!({})))
}

async fn openwrt_login(client: &Client, host: &str, user: &str, pass: &str) -> Result<String, String> {
    let data = ubus_call(
        client,
        host,
        "00000000000000000000000000000000",
        "session",
        "login",
        json!({
            "username": user,
            "password": pass
        }),
    )
    .await?;

    data["ubus_rpc_session"]
        .as_str()
        .map(|s| s.to_string())
        .ok_or_else(|| "فشل تسجيل الدخول إلى OpenWrt: تحقق من اسم المستخدم وكلمة المرور".to_string())
}

async fn openwrt_connect(host: &str, user: &str, pass: &str) -> Result<Value, String> {
    let client = build_http_client(7)?;
    let session = openwrt_login(&client, host, user, pass).await?;
    let board = ubus_call(&client, host, &session, "system", "board", json!({}))
        .await
        .unwrap_or_else(|_| json!({}));
    let model = board["model"].as_str().unwrap_or("OpenWrt Router");
    Ok(json!({
        "success": true,
        "message": format!("متصل بنجاح براوتر {}", model),
        "router_model": model
    }))
}

async fn openwrt_wifi_details(
    host: &str,
    user: &str,
    pass: &str,
    local_ssid: &str,
) -> Result<Value, String> {
    let client = build_http_client(7)?;
    let session = openwrt_login(&client, host, user, pass).await?;
    let data = ubus_call(
        &client,
        host,
        &session,
        "uci",
        "get",
        json!({ "config": "wireless" }),
    )
    .await?;

    let mut ssid = if local_ssid.is_empty() {
        "OpenWrt".to_string()
    } else {
        local_ssid.to_string()
    };
    let mut key = "شبكة مفتوحة أو غير متاح".to_string();
    let mut enc = "WPA2-PSK".to_string();

    if let Some(values) = data["values"].as_object() {
        for (_sec_name, sec_val) in values {
            if sec_val[".type"].as_str() == Some("wifi-iface") {
                if let Some(s) = sec_val["ssid"].as_str() {
                    ssid = s.to_string();
                }
                if let Some(k) = sec_val["key"].as_str() {
                    if !k.is_empty() {
                        key = k.to_string();
                    }
                }
                if let Some(e) = sec_val["encryption"].as_str() {
                    enc = e.to_uppercase();
                }
                break;
            }
        }
    }

    Ok(json!({
        "success": true,
        "ssid": ssid,
        "password": key,
        "security": enc,
        "gateway_ip": host,
        "source": "openwrt_api",
        "note": "تم الجلب من إعدادات OpenWrt UCI"
    }))
}

async fn openwrt_list_devices(host: &str, user: &str, pass: &str) -> Result<Value, String> {
    let client = build_http_client(8)?;
    let session = openwrt_login(&client, host, user, pass).await?;

    let mut blocked_macs: HashSet<String> = HashSet::new();
    if let Ok(fw) = ubus_call(
        &client,
        host,
        &session,
        "uci",
        "get",
        json!({ "config": "firewall" }),
    )
    .await
    {
        if let Some(values) = fw["values"].as_object() {
            for (_k, v) in values {
                if v["name"].as_str() == Some("NetManagerBlock") {
                    if let Some(m) = v["src_mac"].as_str() {
                        blocked_macs.insert(m.to_uppercase());
                    }
                }
            }
        }
    }

    let mut devices = Vec::new();

    if let Ok(leases_obj) = ubus_call(
        &client,
        host,
        &session,
        "luci-rpc",
        "getDHCPLeases",
        json!({}),
    )
    .await
    {
        if let Some(arr) = leases_obj["dhcp_leases"].as_array() {
            for item in arr {
                let ip = item["ipaddr"].as_str().unwrap_or("").to_string();
                if ip.is_empty() {
                    continue;
                }
                let mac = item["macaddr"].as_str().unwrap_or("").to_uppercase();
                let hostname = item["hostname"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("جهاز متصل")
                    .to_string();
                let is_blocked = blocked_macs.contains(&mac);
                let vendor = lookup_mac_vendor(&mac);
                devices.push(DeviceItem {
                    ip: ip.clone(),
                    mac,
                    hostname,
                    vendor,
                    latency_ms: 3,
                    open_services: "DHCP Active".to_string(),
                    is_gateway: ip == host,
                    is_blocked,
                    download_limit_kbps: 0,
                    upload_limit_kbps: 0,
                    status_text: format_status(ip == host, is_blocked, 0, 0),
                });
            }
        }
    }

    if devices.is_empty() {
        if let Ok(file_obj) = ubus_call(
            &client,
            host,
            &session,
            "file",
            "read",
            json!({ "path": "/tmp/dhcp.leases" }),
        )
        .await
        {
            if let Some(content) = file_obj["data"].as_str() {
                for line in content.lines() {
                    let parts: Vec<&str> = line.split_whitespace().collect();
                    if parts.len() >= 4 {
                        let mac = parts[1].to_uppercase();
                        let ip = parts[2].to_string();
                        let hostname = if parts[3] == "*" {
                            "جهاز متصل".to_string()
                        } else {
                            parts[3].to_string()
                        };
                        let is_blocked = blocked_macs.contains(&mac);
                        let vendor = lookup_mac_vendor(&mac);
                        devices.push(DeviceItem {
                            ip: ip.clone(),
                            mac,
                            hostname,
                            vendor,
                            latency_ms: 3,
                            open_services: "DHCP Active".to_string(),
                            is_gateway: ip == host,
                            is_blocked,
                            download_limit_kbps: 0,
                            upload_limit_kbps: 0,
                            status_text: format_status(ip == host, is_blocked, 0, 0),
                        });
                    }
                }
            }
        }
    }

    Ok(json!({
        "success": true,
        "message": format!("تم العثور على {} جهاز عبر OpenWrt", devices.len()),
        "devices": devices
    }))
}

async fn openwrt_toggle_block(
    host: &str,
    user: &str,
    pass: &str,
    mac: &str,
    block: bool,
) -> Result<Value, String> {
    let client = build_http_client(8)?;
    let session = openwrt_login(&client, host, user, pass).await?;
    let target_mac = mac.trim().to_uppercase();

    if !target_mac.contains(':') {
        return Err("عنوان MAC غير متاح للحظر في OpenWrt".to_string());
    }

    if let Ok(fw) = ubus_call(
        &client,
        host,
        &session,
        "uci",
        "get",
        json!({ "config": "firewall" }),
    )
    .await
    {
        if let Some(values) = fw["values"].as_object() {
            for (sec_name, v) in values {
                let r_mac = v["src_mac"].as_str().unwrap_or("").to_uppercase();
                if v["name"].as_str() == Some("NetManagerBlock") && r_mac == target_mac {
                    let _ = ubus_call(
                        &client,
                        host,
                        &session,
                        "uci",
                        "delete",
                        json!({ "config": "firewall", "section": sec_name }),
                    )
                    .await;
                }
            }
        }
    }

    if block {
        let _ = ubus_call(
            &client,
            host,
            &session,
            "uci",
            "add",
            json!({
                "config": "firewall",
                "type": "rule",
                "values": {
                    "name": "NetManagerBlock",
                    "src": "lan",
                    "dest": "wan",
                    "src_mac": target_mac,
                    "target": "REJECT"
                }
            }),
        )
        .await?;
    }

    let _ = ubus_call(
        &client,
        host,
        &session,
        "uci",
        "commit",
        json!({ "config": "firewall" }),
    )
    .await?;

    let _ = ubus_call(
        &client,
        host,
        &session,
        "file",
        "exec",
        json!({ "command": "/etc/init.d/firewall", "params": ["reload"] }),
    )
    .await;

    Ok(json!({
        "success": true,
        "message": if block {
            format!("تم حظر الجهاز {} في جدار حماية OpenWrt", target_mac)
        } else {
            format!("تم إلغاء حظر الجهاز {} في OpenWrt", target_mac)
        }
    }))
}

async fn openwrt_set_speed(
    host: &str,
    user: &str,
    pass: &str,
    ip: &str,
    down_kbps: u32,
    up_kbps: u32,
) -> Result<Value, String> {
    let client = build_http_client(8)?;
    let session = openwrt_login(&client, host, user, pass).await?;
    let clean_ip: String = ip
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect();

    if clean_ip.is_empty() {
        return Err("عنوان IP غير صالح".to_string());
    }

    let script = if down_kbps > 0 || up_kbps > 0 {
        let d = down_kbps.max(64);
        let u = up_kbps.max(64);
        format!(
            "nft add table inet netmgr 2>/dev/null; \
             nft add chain inet netmgr forward '{{ type filter hook forward priority 0; }}' 2>/dev/null; \
             nft flush chain inet netmgr forward 2>/dev/null; \
             nft add rule inet netmgr forward ip daddr {} limit rate over {} kbytes/second drop; \
             nft add rule inet netmgr forward ip saddr {} limit rate over {} kbytes/second drop",
            clean_ip,
            (d / 8).max(8),
            clean_ip,
            (u / 8).max(8)
        )
    } else {
        "nft flush chain inet netmgr forward 2>/dev/null || true".to_string()
    };

    ubus_call(
        &client,
        host,
        &session,
        "file",
        "exec",
        json!({
            "command": "/bin/sh",
            "params": ["-c", script]
        }),
    )
    .await?;

    Ok(json!({
        "success": true,
        "message": if down_kbps > 0 || up_kbps > 0 {
            format!("تم تطبيق تحديد السرعة على {} في OpenWrt", clean_ip)
        } else {
            format!("تمت إزالة تحديد السرعة في OpenWrt للجهاز {}", clean_ip)
        }
    }))
}

// ============================================================================
// JNI Exports for Android (com.netmanager.app.RustBridge)
// ============================================================================

#[no_mangle]
pub extern "system" fn Java_com_netmanager_app_RustBridge_checkRootStatus<'local>(
    mut env: JNIEnv<'local>,
    _thiz: JObject<'local>,
) -> jstring {
    let rooted = has_root_access();
    let res = json!({
        "rooted": rooted,
        "label": if rooted {
            "صلاحية الروت مفعلة (Root / su نشط)"
        } else {
            "الوضع القياسي (بدون روت)"
        }
    });
    value_to_jstring(&mut env, &res)
}

#[no_mangle]
pub extern "system" fn Java_com_netmanager_app_RustBridge_parseWifiQrPayload<'local>(
    mut env: JNIEnv<'local>,
    _thiz: JObject<'local>,
    qr_text: JString<'local>,
) -> jstring {
    let raw = jstr_to_string(&mut env, &qr_text);
    let res = match parse_wifi_qr_string(&raw) {
        Ok((ssid, password, security)) => json!({
            "success": true,
            "ssid": ssid,
            "password": password,
            "security": security
        }),
        Err(e) => json!({
            "success": false,
            "message": e
        }),
    };
    value_to_jstring(&mut env, &res)
}

#[no_mangle]
pub extern "system" fn Java_com_netmanager_app_RustBridge_connectRouter<'local>(
    mut env: JNIEnv<'local>,
    _thiz: JObject<'local>,
    router_type: JString<'local>,
    gateway_ip: JString<'local>,
    username: JString<'local>,
    password: JString<'local>,
) -> jstring {
    let r_type = jstr_to_string(&mut env, &router_type);
    let host = normalize_gateway_host(&jstr_to_string(&mut env, &gateway_ip));
    let user = jstr_to_string(&mut env, &username);
    let pass = jstr_to_string(&mut env, &password);

    let response = match r_type.as_str() {
        "auto_scan" => {
            let model = match runtime() {
                Ok(rt) => rt.block_on(detect_router_fingerprint(&host)),
                Err(_) => host.clone(),
            };
            json!({
                "success": true,
                "message": format!("تم الاتصال بالشبكة واكتشاف البوابة: {}", model),
                "router_model": model
            })
        }
        "root_direct" => {
            if has_root_access() {
                json!({
                    "success": true,
                    "message": "تم تفعيل وضع الروت المباشر (su) بنجاح",
                    "router_model": "تحكم مباشر بصلاحيات الروت (Root Direct)"
                })
            } else {
                json!({
                    "success": false,
                    "message": "لم يتم منح صلاحية الروت (Magisk / KernelSU). اختر الفحص الذكي التلقائي إذا كان هاتفك بدون روت."
                })
            }
        }
        "mikrotik" => match runtime() {
            Ok(rt) => rt
                .block_on(mikrotik_connect(&host, &user, &pass))
                .unwrap_or_else(|e| json!({ "success": false, "message": e })),
            Err(e) => json!({ "success": false, "message": e }),
        },
        "openwrt" => match runtime() {
            Ok(rt) => rt
                .block_on(openwrt_connect(&host, &user, &pass))
                .unwrap_or_else(|e| json!({ "success": false, "message": e })),
            Err(e) => json!({ "success": false, "message": e }),
        },
        "demo" => json!({
            "success": true,
            "message": "وضع التجربة الافتراضي مفعل",
            "router_model": "محاكي اختباري (Rust Core)"
        }),
        _ => json!({ "success": false, "message": "نوع الوضع غير معروف" }),
    };

    value_to_jstring(&mut env, &response)
}

#[no_mangle]
pub extern "system" fn Java_com_netmanager_app_RustBridge_getWifiDetails<'local>(
    mut env: JNIEnv<'local>,
    _thiz: JObject<'local>,
    router_type: JString<'local>,
    gateway_ip: JString<'local>,
    username: JString<'local>,
    password: JString<'local>,
    local_ssid: JString<'local>,
) -> jstring {
    let r_type = jstr_to_string(&mut env, &router_type);
    let host = normalize_gateway_host(&jstr_to_string(&mut env, &gateway_ip));
    let user = jstr_to_string(&mut env, &username);
    let pass = jstr_to_string(&mut env, &password);
    let ssid_hint = jstr_to_string(&mut env, &local_ssid);

    let response = match r_type.as_str() {
        "root_direct" => match read_saved_wifi_password_via_root(&ssid_hint) {
            Ok((found_ssid, found_pass)) => json!({
                "success": true,
                "ssid": found_ssid,
                "password": found_pass,
                "security": "WPA2/WPA3 (مقروء مباشرة بالروت)",
                "gateway_ip": host,
                "source": "root_store",
                "note": "تمت قراءة كلمة المرور المحفوظة من ملف نظام أندرويد مباشرة"
            }),
            Err(e) => json!({
                "success": false,
                "message": e
            }),
        },
        "auto_scan" => {
            if let Ok((found_ssid, found_pass)) = read_saved_wifi_password_via_root(&ssid_hint) {
                json!({
                    "success": true,
                    "ssid": found_ssid,
                    "password": found_pass,
                    "security": "WPA2/WPA3 (تم الجلب بالروت تلقائياً)",
                    "gateway_ip": host,
                    "source": "root_store",
                    "note": "تم استخراج كلمة المرور تلقائياً عبر صلاحية الروت"
                })
            } else {
                let display_ssid = if ssid_hint.is_empty() {
                    "الشبكة المتصلة حالياً".to_string()
                } else {
                    ssid_hint
                };
                json!({
                    "success": true,
                    "ssid": display_ssid,
                    "password": "",
                    "security": "محمي بعزل أندرويد 10+ (بدون روت)",
                    "gateway_ip": host,
                    "source": "needs_qr_or_router",
                    "note": "بدون روت: استخرجها بزر باركود Wi-Fi أو من لوحة الراوتر الذكية"
                })
            }
        }
        "mikrotik" => match runtime() {
            Ok(rt) => rt
                .block_on(mikrotik_wifi_details(&host, &user, &pass, &ssid_hint))
                .unwrap_or_else(|e| json!({ "success": false, "message": e })),
            Err(e) => json!({ "success": false, "message": e }),
        },
        "openwrt" => match runtime() {
            Ok(rt) => rt
                .block_on(openwrt_wifi_details(&host, &user, &pass, &ssid_hint))
                .unwrap_or_else(|e| json!({ "success": false, "message": e })),
            Err(e) => json!({ "success": false, "message": e }),
        },
        "demo" => {
            let demo_pass = demo_state()
                .lock()
                .map(|s| s.wifi_password.clone())
                .unwrap_or_else(|_| "DemoPassword@2027".to_string());
            json!({
                "success": true,
                "ssid": if ssid_hint.is_empty() { "Demo_WiFi_5G".to_string() } else { ssid_hint },
                "password": demo_pass,
                "security": "WPA2-Personal (تجريبي)",
                "gateway_ip": host,
                "source": "demo",
                "note": "بيانات افتراضية للاختبار فقط"
            })
        }
        _ => json!({ "success": false, "message": "نوع الوضع غير مدعوم" }),
    };

    value_to_jstring(&mut env, &response)
}

#[no_mangle]
pub extern "system" fn Java_com_netmanager_app_RustBridge_listConnectedDevices<'local>(
    mut env: JNIEnv<'local>,
    _thiz: JObject<'local>,
    router_type: JString<'local>,
    gateway_ip: JString<'local>,
    username: JString<'local>,
    password: JString<'local>,
) -> jstring {
    let r_type = jstr_to_string(&mut env, &router_type);
    let host = normalize_gateway_host(&jstr_to_string(&mut env, &gateway_ip));
    let user = jstr_to_string(&mut env, &username);
    let pass = jstr_to_string(&mut env, &password);

    let response = match r_type.as_str() {
        "auto_scan" => match runtime() {
            Ok(rt) => rt
                .block_on(scan_live_subnet(&host, true))
                .unwrap_or_else(|e| json!({ "success": false, "message": e })),
            Err(e) => json!({ "success": false, "message": e }),
        },
        "root_direct" => match runtime() {
            Ok(rt) => rt
                .block_on(scan_live_subnet(&host, true))
                .unwrap_or_else(|e| json!({ "success": false, "message": e })),
            Err(e) => json!({ "success": false, "message": e }),
        },
        "mikrotik" => match runtime() {
            Ok(rt) => rt
                .block_on(mikrotik_list_devices(&host, &user, &pass))
                .unwrap_or_else(|e| json!({ "success": false, "message": e })),
            Err(e) => json!({ "success": false, "message": e }),
        },
        "openwrt" => match runtime() {
            Ok(rt) => rt
                .block_on(openwrt_list_devices(&host, &user, &pass))
                .unwrap_or_else(|e| json!({ "success": false, "message": e })),
            Err(e) => json!({ "success": false, "message": e }),
        },
        "demo" => {
            let list = demo_state()
                .lock()
                .map(|s| s.devices.clone())
                .unwrap_or_default();
            json!({
                "success": true,
                "message": format!("وضع التجربة: {} أجهزة افتراضية", list.len()),
                "devices": list
            })
        }
        _ => json!({ "success": false, "message": "نوع الوضع غير مدعوم" }),
    };

    value_to_jstring(&mut env, &response)
}

#[no_mangle]
pub extern "system" fn Java_com_netmanager_app_RustBridge_toggleBlockDevice<'local>(
    mut env: JNIEnv<'local>,
    _thiz: JObject<'local>,
    router_type: JString<'local>,
    gateway_ip: JString<'local>,
    username: JString<'local>,
    password: JString<'local>,
    mac_address: JString<'local>,
    ip_address: JString<'local>,
    block: jboolean,
) -> jstring {
    let r_type = jstr_to_string(&mut env, &router_type);
    let host = normalize_gateway_host(&jstr_to_string(&mut env, &gateway_ip));
    let user = jstr_to_string(&mut env, &username);
    let pass = jstr_to_string(&mut env, &password);
    let mac = jstr_to_string(&mut env, &mac_address);
    let ip = jstr_to_string(&mut env, &ip_address);
    let should_block = block != 0;

    if ip == host {
        return value_to_jstring(
            &mut env,
            &json!({
                "success": false,
                "message": "لا يمكن فصل بوابة الراوتر الرئيسية نفسها!"
            }),
        );
    }

    let response = match r_type.as_str() {
        "root_direct" => match apply_root_traffic_control(&ip, &mac, Some(should_block), None) {
            Ok(msg) => json!({ "success": true, "message": msg }),
            Err(e) => json!({ "success": false, "message": e }),
        },
        "auto_scan" => {
            if has_root_access() {
                match apply_root_traffic_control(&ip, &mac, Some(should_block), None) {
                    Ok(msg) => json!({ "success": true, "message": msg }),
                    Err(e) => json!({ "success": false, "message": e }),
                }
            } else {
                json!({
                    "success": false,
                    "needs_router_panel": true,
                    "message": "على الهواتف بدون روت، يتم فصل الجهاز من لوحة تحكم الراوتر المدمجة (سيتم نسخ IP/MAC وتعبئة الدخول تلقائياً)"
                })
            }
        }
        "mikrotik" => match runtime() {
            Ok(rt) => rt
                .block_on(mikrotik_toggle_block(&host, &user, &pass, &mac, should_block))
                .unwrap_or_else(|e| json!({ "success": false, "message": e })),
            Err(e) => json!({ "success": false, "message": e }),
        },
        "openwrt" => match runtime() {
            Ok(rt) => rt
                .block_on(openwrt_toggle_block(&host, &user, &pass, &mac, should_block))
                .unwrap_or_else(|e| json!({ "success": false, "message": e })),
            Err(e) => json!({ "success": false, "message": e }),
        },
        "demo" => {
            if let Ok(mut st) = demo_state().lock() {
                for dev in st.devices.iter_mut() {
                    if dev.ip == ip || dev.mac.eq_ignore_ascii_case(&mac) {
                        dev.is_blocked = should_block;
                        dev.status_text = format_status(
                            dev.is_gateway,
                            dev.is_blocked,
                            dev.download_limit_kbps,
                            dev.upload_limit_kbps,
                        );
                    }
                }
            }
            json!({
                "success": true,
                "message": if should_block {
                    format!("(تجريبي) تم فصل الجهاز {}", ip)
                } else {
                    format!("(تجريبي) تمت إعادة الاتصال للجهاز {}", ip)
                }
            })
        }
        _ => json!({ "success": false, "message": "نوع الوضع غير مدعوم" }),
    };

    value_to_jstring(&mut env, &response)
}

#[no_mangle]
pub extern "system" fn Java_com_netmanager_app_RustBridge_setDeviceSpeedLimit<'local>(
    mut env: JNIEnv<'local>,
    _thiz: JObject<'local>,
    router_type: JString<'local>,
    gateway_ip: JString<'local>,
    username: JString<'local>,
    password: JString<'local>,
    ip_address: JString<'local>,
    mac_address: JString<'local>,
    download_kbps: jint,
    upload_kbps: jint,
) -> jstring {
    let r_type = jstr_to_string(&mut env, &router_type);
    let host = normalize_gateway_host(&jstr_to_string(&mut env, &gateway_ip));
    let user = jstr_to_string(&mut env, &username);
    let pass = jstr_to_string(&mut env, &password);
    let ip = jstr_to_string(&mut env, &ip_address);
    let mac = jstr_to_string(&mut env, &mac_address);
    let down = if download_kbps < 0 { 0 } else { download_kbps as u32 };
    let up = if upload_kbps < 0 { 0 } else { upload_kbps as u32 };

    if ip == host {
        return value_to_jstring(
            &mut env,
            &json!({
                "success": false,
                "message": "لا يمكن تبطيء سرعة بوابة الراوتر الرئيسية!"
            }),
        );
    }

    let response = match r_type.as_str() {
        "root_direct" => match apply_root_traffic_control(&ip, &mac, None, Some((down, up))) {
            Ok(msg) => json!({ "success": true, "message": msg }),
            Err(e) => json!({ "success": false, "message": e }),
        },
        "auto_scan" => {
            if has_root_access() {
                match apply_root_traffic_control(&ip, &mac, None, Some((down, up))) {
                    Ok(msg) => json!({ "success": true, "message": msg }),
                    Err(e) => json!({ "success": false, "message": e }),
                }
            } else {
                json!({
                    "success": false,
                    "needs_router_panel": true,
                    "message": "على الراوترات المنزلية بدون روت، اضبط السرعة (QoS / Bandwidth Control) من لوحة الراوتر المدمجة"
                })
            }
        }
        "mikrotik" => match runtime() {
            Ok(rt) => rt
                .block_on(mikrotik_set_speed(&host, &user, &pass, &ip, down, up))
                .unwrap_or_else(|e| json!({ "success": false, "message": e })),
            Err(e) => json!({ "success": false, "message": e }),
        },
        "openwrt" => match runtime() {
            Ok(rt) => rt
                .block_on(openwrt_set_speed(&host, &user, &pass, &ip, down, up))
                .unwrap_or_else(|e| json!({ "success": false, "message": e })),
            Err(e) => json!({ "success": false, "message": e }),
        },
        "demo" => {
            if let Ok(mut st) = demo_state().lock() {
                for dev in st.devices.iter_mut() {
                    if dev.ip == ip || dev.mac.eq_ignore_ascii_case(&mac) {
                        dev.download_limit_kbps = down;
                        dev.upload_limit_kbps = up;
                        dev.status_text = format_status(dev.is_gateway, dev.is_blocked, down, up);
                    }
                }
            }
            json!({
                "success": true,
                "message": if down > 0 || up > 0 {
                    format!("(تجريبي) تم تبطيء سرعة {} إلى {}↓ / {}↑ Kbps", ip, down, up)
                } else {
                    format!("(تجريبي) تمت استعادة السرعة الكاملة للجهاز {}", ip)
                }
            })
        }
        _ => json!({ "success": false, "message": "نوع الوضع غير مدعوم" }),
    };

    value_to_jstring(&mut env, &response)
}
