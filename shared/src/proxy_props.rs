//! Where a dial goes behind a company proxy, whatever the entries and the answer here: what
//! `no_proxy` names never reaches the proxy, a private target reaches it only where
//! `private_via_proxy` names it, a public one always does otherwise, and a name the resolver
//! here didn't answer goes by name, or nowhere under `by_address`. The patterns' meaning is
//! the model's own, written out for the entries below. A fixed seed, so every run tries the
//! same cases (`PROPTEST_RNG_SEED` explores others).

use std::net::IpAddr;

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};

use super::{Lookup, Route, UpstreamProxy};

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x7072_6f78_7900),
        failure_persistence: None,
        ..Config::default()
    }
}

const HOSTS: &[&str] = &[
    "api.example.com",
    "example.com",
    "git.corp.example",
    "corp.example",
    "wiki.lan",
    "10.0.0.5",
    "93.184.216.34",
    "fd12::1",
];

const PUBLIC: &[&str] = &[
    "93.184.216.34",
    "93.184.217.1",
    "8.8.8.8",
    "2606:4700::1111",
];
const PRIVATE: &[&str] = &[
    "10.0.0.5",
    "10.9.9.9",
    "192.168.1.20",
    "fd12::1",
    "100.64.0.1",
];

const ENTRIES: &[&str] = &[
    "*.corp.example",
    "api.example.com",
    "wiki.lan",
    "10.0.0.0/8",
    "93.184.216.0/24",
    "fd00::/8",
    "8.8.8.8",
];

/// Whether `entry` covers `name` (a host or an address), as the docs say an entry reads: an
/// exact host, `*.` for the names under a domain but not the domain, an address, a CIDR.
fn covers(entry: &str, name: &str) -> bool {
    match entry {
        "*.corp.example" => name.ends_with(".corp.example"),
        "10.0.0.0/8" => name.starts_with("10."),
        "93.184.216.0/24" => name.starts_with("93.184.216."),
        "fd00::/8" => name.starts_with("fd"),
        exact => exact == name,
    }
}

fn named(entries: &[&str], host: &str, addrs: &[IpAddr]) -> bool {
    entries
        .iter()
        .any(|e| covers(e, host) || addrs.iter().any(|a| covers(e, &a.to_string())))
}

fn private(a: &IpAddr) -> bool {
    PRIVATE.contains(&a.to_string().as_str())
}

proptest! {
    #![proptest_config(config(4096))]

    #[test]
    fn a_dial_reaches_the_proxy_only_where_the_entries_send_it(
        host in prop::sample::select(HOSTS),
        found in prop::option::weighted(
            0.8,
            prop::collection::vec(
                prop::sample::select([PUBLIC, PRIVATE].concat()),
                1..=3,
            ),
        ),
        no_proxy in prop::sample::subsequence(ENTRIES, 0..=2),
        private_via_proxy in prop::sample::subsequence(ENTRIES, 0..=2),
        by_address in any::<bool>(),
    ) {
        let p = UpstreamProxy {
            host: "proxy.corp.example".into(),
            port: 8080,
            no_proxy: no_proxy.iter().map(|e| e.to_string()).collect(),
            private_via_proxy: private_via_proxy.iter().map(|e| e.to_string()).collect(),
            by_address,
            username: None,
        };
        let addrs: Vec<IpAddr> = found.iter().flatten().map(|a| a.parse().unwrap()).collect();
        let lookup = match found {
            Some(_) => Lookup::Found(&addrs),
            None => Lookup::None,
        };
        let via = if by_address { Route::ByAddress } else { Route::ByName };
        let want = if named(&no_proxy, host, &addrs) {
            Ok(Route::Direct)
        } else if found.is_none() {
            if by_address { Err(()) } else { Ok(Route::ByName) }
        } else if addrs.iter().any(private) && !named(&private_via_proxy, host, &addrs) {
            Ok(Route::Direct)
        } else {
            Ok(via)
        };
        prop_assert_eq!(p.route(host, lookup).map_err(|_| ()), want);
        // What goes direct dials only the addresses that earned it: a public one only where
        // `no_proxy` names it or the host, and at least one.
        if want == Ok(Route::Direct) && found.is_some() {
            let direct = p.direct_addrs(host, &addrs);
            prop_assert!(!direct.is_empty());
            for a in &direct {
                prop_assert!(
                    named(&no_proxy, host, &[]) || named(&no_proxy, "", &[*a]) || private(a),
                    "{a} of {addrs:?} went direct"
                );
            }
        }
        // The gate's check before any lookup agrees with the route.
        if p.direct_by_name(host) {
            prop_assert_eq!(p.route(host, lookup).ok(), Some(Route::Direct));
        }
    }
}
