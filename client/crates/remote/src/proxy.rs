//! Which proxy to use, by the rules of Go's `http.ProxyFromEnvironment`, so
//! both clients take the same way out.

use std::net::IpAddr;

use url::{Host, Url};

/// The proxy settings of the environment.
#[derive(Clone, Debug, Default)]
pub(crate) struct ProxyEnv {
    https: Option<Url>,
    http: Option<Url>,
    no_proxy: String,
}

impl ProxyEnv {
    /// `get` looks up an environment variable.
    pub fn new(get: impl Fn(&str) -> Option<String>) -> Self {
        let any = |upper: &str| {
            [upper.to_string(), upper.to_lowercase()]
                .iter()
                .find_map(|name| get(name).filter(|v| !v.is_empty()))
        };
        let http = any("HTTP_PROXY").and_then(|v| parse(&v));
        ProxyEnv {
            https: any("HTTPS_PROXY").and_then(|v| parse(&v)),
            // In a CGI program a request header could have set it.
            http: http.filter(|_| get("REQUEST_METHOD").is_none_or(|v| v.is_empty())),
            no_proxy: any("NO_PROXY").unwrap_or_default().to_lowercase(),
        }
    }

    /// The proxy for a `wss` or `ws` address. Never one for this machine.
    pub fn pick(&self, target: &Url) -> Option<&Url> {
        let proxy = match target.scheme() {
            "wss" => self.https.as_ref(),
            _ => self.http.as_ref(),
        }?;
        let port = target.port_or_known_default()?;
        let (name, ip) = match target.host()? {
            Host::Domain(name) => (name.to_lowercase(), None),
            Host::Ipv4(ip) => (ip.to_string(), Some(IpAddr::V4(ip))),
            Host::Ipv6(ip) => (ip.to_string(), Some(IpAddr::V6(ip).to_canonical())),
        };
        if name == "localhost" || ip.is_some_and(|ip| ip.is_loopback()) {
            return None;
        }
        let direct = self
            .no_proxy
            .split(',')
            .map(str::trim)
            .filter(|rule| !rule.is_empty())
            .any(|rule| matches(rule, &name, ip, port));
        (!direct).then_some(proxy)
    }
}

/// A full address, or `host[:port]` for an HTTP proxy.
fn parse(text: &str) -> Option<Url> {
    Url::parse(text)
        .ok()
        .filter(Url::has_host)
        .or_else(|| Url::parse(&format!("http://{text}")).ok())
}

fn matches(rule: &str, name: &str, ip: Option<IpAddr>, port: u16) -> bool {
    if rule == "*" {
        return true;
    }
    if let Some((net, bits)) = rule.split_once('/')
        && let (Ok(net), Ok(bits)) = (net.parse::<IpAddr>(), bits.parse::<u32>())
    {
        return ip.is_some_and(|ip| in_network(ip, net, bits));
    }
    let (host, rule_port) = split_port(rule);
    if rule_port.is_some_and(|p| p != port.to_string()) || host.is_empty() {
        return false;
    }
    if let Ok(rule_ip) = host.parse::<IpAddr>() {
        return ip == Some(rule_ip.to_canonical());
    }
    if ip.is_some() {
        return false;
    }
    // `foo.com` covers itself and what is below it; `.foo.com` and
    // `*.foo.com` only the latter.
    let host = host
        .strip_prefix('*')
        .filter(|h| h.starts_with('.'))
        .unwrap_or(host);
    match host.strip_prefix('.') {
        Some(_) => name.ends_with(host),
        None => name == host || name.strip_suffix(host).is_some_and(|n| n.ends_with('.')),
    }
}

fn split_port(rule: &str) -> (&str, Option<&str>) {
    if let Some(rest) = rule.strip_prefix('[') {
        let (host, after) = rest.split_once(']').unwrap_or((rest, ""));
        return (host, after.strip_prefix(':'));
    }
    match rule.split_once(':') {
        Some((host, port)) if !port.contains(':') => (host, Some(port)),
        _ => (rule, None),
    }
}

fn in_network(ip: IpAddr, net: IpAddr, bits: u32) -> bool {
    match (ip, net) {
        (IpAddr::V4(ip), IpAddr::V4(net)) if bits <= 32 => {
            (ip.to_bits() ^ net.to_bits())
                .checked_shr(32 - bits)
                .unwrap_or(0)
                == 0
        }
        (IpAddr::V6(ip), IpAddr::V6(net)) if bits <= 128 => {
            (ip.to_bits() ^ net.to_bits())
                .checked_shr(128 - bits)
                .unwrap_or(0)
                == 0
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picked(env: &[(&str, &str)], target: &str) -> Option<String> {
        let get = |name: &str| {
            let found = env.iter().find(|(n, _)| *n == name);
            found.map(|(_, v)| v.to_string())
        };
        let env = ProxyEnv::new(get);
        env.pick(&Url::parse(target).unwrap()).map(Url::to_string)
    }

    #[test]
    fn each_scheme_has_its_proxy_and_this_machine_none() {
        let env = [("HTTPS_PROXY", "p:1"), ("http_proxy", "socks5://q:2")];
        assert_eq!(picked(&env, "wss://host").unwrap(), "http://p:1/");
        assert_eq!(picked(&env, "ws://host").unwrap(), "socks5://q:2");
        for target in ["wss://localhost", "ws://127.0.0.9:80", "wss://[::1]"] {
            assert_eq!(picked(&env, target), None, "{target}");
        }
        assert_eq!(picked(&[("ALL_PROXY", "p:1")], "wss://host"), None);
        let cgi = [("HTTP_PROXY", "p:1"), ("REQUEST_METHOD", "GET")];
        assert_eq!(picked(&cgi, "ws://host"), None);
    }

    #[test]
    fn no_proxy_rules_match_as_in_go() {
        for (rule, target, direct) in [
            ("*", "wss://a.com", true),
            ("a.com", "wss://a.com", true),
            ("a.com", "wss://x.a.com", true),
            ("a.com", "wss://ba.com", false),
            (".a.com", "wss://a.com", false),
            ("*.a.com", "wss://x.a.com", true),
            ("b.com, A.com:443", "wss://a.com", true),
            ("a.com:444", "wss://a.com", false),
            ("10.0.0.0/8", "wss://10.1.2.3", true),
            ("10.0.0.0/8", "wss://11.1.2.3", false),
            ("0.0.0.0/0", "wss://11.1.2.3", true),
            ("10.1.2.3", "wss://10.1.2.3", true),
            ("10.1.2.3:1", "wss://10.1.2.3", false),
            ("2.3", "wss://10.1.2.3", false),
            ("fd00::/8", "wss://[fd12::1]", true),
            ("[fd12::1]:443", "wss://[fd12::1]", true),
            ("fd12::1", "wss://[fd12::1]", true),
        ] {
            let env = [("https_proxy", "p:1"), ("no_proxy", rule)];
            assert_eq!(picked(&env, target).is_none(), direct, "{rule} {target}");
        }
    }
}
