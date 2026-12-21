//! Look up a public wallet address: what it holds and, where free public data
//! allows it, how much it has received and sent. Read-only: it only ever needs
//! the public address, never a private key or recovery phrase.
//!
//! Sources (free, no account needed):
//!   Bitcoin   mempool.space          balance, total received, total sent, transactions
//!   Ethereum  eth.blockscout.com     ETH balance, transactions, USDT (ERC-20)
//!   Solana    Solana public RPC      SOL balance, USDT (SPL), recent transactions
//!   Tron      TronGrid               TRX balance, USDT (TRC-20)
//!   Prices    CoinGecko              US dollar prices

use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::json::{self, J};
use crate::net;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Chain {
    Btc,
    Eth,
    Sol,
    Tron,
}

impl Chain {
    pub fn name(self) -> &'static str {
        match self {
            Chain::Btc => "Bitcoin",
            Chain::Eth => "Ethereum",
            Chain::Sol => "Solana",
            Chain::Tron => "Tron",
        }
    }
    pub fn coin(self) -> &'static str {
        match self {
            Chain::Btc => "BTC",
            Chain::Eth => "ETH",
            Chain::Sol => "SOL",
            Chain::Tron => "TRX",
        }
    }
    fn gecko(self) -> &'static str {
        match self {
            Chain::Btc => "bitcoin",
            Chain::Eth => "ethereum",
            Chain::Sol => "solana",
            Chain::Tron => "tron",
        }
    }
}

const B58: &str = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

/// Tell the network from the address format.
pub fn detect(a: &str) -> Option<Chain> {
    let a = a.trim();
    let b58 = |s: &str| s.chars().all(|c| B58.contains(c));
    if a.len() == 42 && (a.starts_with("0x") || a.starts_with("0X")) && a[2..].chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(Chain::Eth);
    }
    let lower = a.to_ascii_lowercase();
    if lower.starts_with("bc1") && (14..=74).contains(&a.len()) && lower.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Some(Chain::Btc);
    }
    if a.starts_with('T') && a.len() == 34 && b58(a) {
        return Some(Chain::Tron);
    }
    if (a.starts_with('1') || a.starts_with('3')) && (26..=35).contains(&a.len()) && b58(a) {
        return Some(Chain::Btc);
    }
    if (32..=44).contains(&a.len()) && b58(a) {
        return Some(Chain::Sol);
    }
    None
}

#[derive(Clone, Default)]
pub struct Report {
    pub chain: Option<Chain>,
    pub address: String,
    pub balance: f64,
    pub price: Option<f64>,
    pub received: Option<f64>,
    pub sent: Option<f64>,
    pub txs: Option<String>,
    /// USDT held on this network (None when the network has no USDT or it couldn't be read)
    pub usdt: Option<f64>,
    pub notes: Vec<String>,
}

#[derive(Clone, Default)]
pub struct State {
    pub busy: bool,
    pub report: Option<Report>,
    pub error: Option<String>,
}

fn post(hwnd: isize, msg: u32) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as _)), msg, WPARAM(0), LPARAM(0));
    }
}

pub fn lookup(addr: String, hwnd: isize, msg: u32, st: Arc<Mutex<State>>) {
    let addr = addr.trim().to_string();
    let Some(chain) = detect(&addr) else {
        if let Ok(mut g) = st.lock() {
            g.error = Some("That doesn't look like a Bitcoin, Ethereum, Solana or Tron address".into());
            g.report = None;
        }
        post(hwnd, msg);
        return;
    };
    if let Ok(mut g) = st.lock() {
        if g.busy {
            return;
        }
        g.busy = true;
        g.error = None;
    }
    post(hwnd, msg);
    std::thread::spawn(move || {
        let r = match chain {
            Chain::Btc => btc(&addr),
            Chain::Eth => eth(&addr),
            Chain::Sol => sol(&addr),
            Chain::Tron => tron(&addr),
        };
        let r = r.map(|mut rep| {
            rep.chain = Some(chain);
            rep.address = addr.clone();
            if rep.price.is_none() {
                rep.price = price(chain);
            }
            rep
        });
        if let Ok(mut g) = st.lock() {
            g.busy = false;
            match r {
                Ok(rep) => {
                    g.report = Some(rep);
                    g.error = None;
                }
                Err(e) => g.error = Some(e),
            }
        }
        post(hwnd, msg);
    });
}

fn get_json(host: &str, path: &str) -> Result<J, String> {
    let r = net::get(host, path)?;
    if r.status == 429 {
        return Err("Too many lookups for now. Try again in a minute".into());
    }
    if r.status == 404 || r.status == 400 || r.status == 422 {
        return Err("The network didn't recognise that address".into());
    }
    if r.status != 200 {
        return Err(format!("The lookup service had a problem (error {})", r.status));
    }
    json::parse(&r.body).ok_or_else(|| "The lookup service sent something unexpected".into())
}

fn price(c: Chain) -> Option<f64> {
    let j = get_json("api.coingecko.com", &format!("/api/v3/simple/price?ids={}&vs_currencies=usd", c.gecko())).ok()?;
    j.get(c.gecko()).get("usd").num()
}

fn btc(a: &str) -> Result<Report, String> {
    let j = get_json("mempool.space", &format!("/api/address/{}", a))?;
    let (c, m) = (j.get("chain_stats"), j.get("mempool_stats"));
    let sum = |k: &str| c.get(k).num().unwrap_or(0.0) + m.get(k).num().unwrap_or(0.0);
    let received = sum("funded_txo_sum") / 1e8;
    let sent = sum("spent_txo_sum") / 1e8;
    let txs = sum("tx_count") as u64;
    let mut notes = vec!["USDT doesn't run on Bitcoin, so there's none to show here".to_string()];
    if m.get("tx_count").num().unwrap_or(0.0) > 0.0 {
        notes.push("Includes transactions that aren't confirmed yet".into());
    }
    Ok(Report {
        balance: received - sent,
        received: Some(received),
        sent: Some(sent),
        txs: Some(txs.to_string()),
        notes,
        ..Default::default()
    })
}

const ETH_USDT: &str = "0xdac17f958d2ee523a2206206994597c13d831ec7";

fn eth(a: &str) -> Result<Report, String> {
    let j = get_json("eth.blockscout.com", &format!("/api/v2/addresses/{}", a))?;
    let balance = j.get("coin_balance").num().unwrap_or(0.0) / 1e18;
    let price = j.get("exchange_rate").num();
    let txs = get_json("eth.blockscout.com", &format!("/api/v2/addresses/{}/counters", a))
        .ok()
        .and_then(|c| c.get("transactions_count").num())
        .map(|n| (n as u64).to_string());
    let mut notes = Vec::new();
    let usdt = match get_json("eth.blockscout.com", &format!("/api/v2/addresses/{}/token-balances", a)) {
        Ok(list) => {
            let mut v = 0.0;
            for t in list.arr() {
                let tok = t.get("token");
                let addr = tok.get("address_hash").str().or_else(|| tok.get("address").str()).unwrap_or("");
                if addr.eq_ignore_ascii_case(ETH_USDT) {
                    let dec = tok.get("decimals").num().unwrap_or(6.0) as i32;
                    v += t.get("value").num().unwrap_or(0.0) / 10f64.powi(dec);
                }
            }
            Some(v)
        }
        Err(_) => {
            notes.push("Couldn't read the USDT balance just now".into());
            None
        }
    };
    notes.push("Total sent and received aren't available from free public data for Ethereum".into());
    Ok(Report { balance, price, txs, usdt, notes, ..Default::default() })
}

const SOL_USDT: &str = "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB";

fn rpc(method: &str, params: &str) -> Result<J, String> {
    let body = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"{}","params":{}}}"#, method, params);
    let r = net::post_json("api.mainnet-beta.solana.com", "/", &body)?;
    if r.status == 429 {
        return Err("Too many lookups for now. Try again in a minute".into());
    }
    let j = json::parse(&r.body).ok_or("The Solana network sent something unexpected")?;
    if !j.get("error").is_null() {
        let m = j.get("error").get("message").str().unwrap_or("");
        if m.contains("Invalid param") {
            return Err("The network didn't recognise that address".into());
        }
        return Err(format!("The Solana network said: {}", m));
    }
    Ok(j.get("result").clone())
}

fn sol(a: &str) -> Result<Report, String> {
    let bal = rpc("getBalance", &format!(r#"["{}"]"#, a))?;
    let balance = bal.get("value").num().unwrap_or(0.0) / 1e9;
    let mut notes = Vec::new();
    let usdt = rpc("getTokenAccountsByOwner", &format!(r#"["{}",{{"mint":"{}"}},{{"encoding":"jsonParsed"}}]"#, a, SOL_USDT))
        .map(|r| {
            r.get("value")
                .arr()
                .iter()
                .filter_map(|acc| acc.get("account").get("data").get("parsed").get("info").get("tokenAmount").get("uiAmountString").num())
                .sum::<f64>()
        })
        .map_err(|_| notes.push("Couldn't read the USDT balance just now".into()))
        .ok();
    let txs = rpc("getSignaturesForAddress", &format!(r#"["{}",{{"limit":1000}}]"#, a))
        .ok()
        .map(|r| r.arr().len())
        .map(|n| if n >= 1000 { "1,000+".to_string() } else { n.to_string() });
    notes.push("Total sent and received aren't available from free public data for Solana".into());
    Ok(Report { balance, txs, usdt, notes, ..Default::default() })
}

const TRON_USDT: &str = "TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t";

fn tron(a: &str) -> Result<Report, String> {
    let j = get_json("api.trongrid.io", &format!("/v1/accounts/{}", a))?;
    let acc = j.get("data").at(0);
    let mut notes = Vec::new();
    if acc.is_null() {
        notes.push("This address hasn't been used on Tron yet".into());
    }
    let balance = acc.get("balance").num().unwrap_or(0.0) / 1e6;
    let mut usdt = 0.0;
    for t in acc.get("trc20").arr() {
        for (k, v) in t.obj() {
            if k == TRON_USDT {
                usdt += v.num().unwrap_or(0.0) / 1e6;
            }
        }
    }
    notes.push("Total sent and received aren't available from free public data for Tron".into());
    Ok(Report { balance, usdt: Some(usdt), notes, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects() {
        assert_eq!(detect("bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq"), Some(Chain::Btc));
        assert_eq!(detect("1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNa"), Some(Chain::Btc));
        assert_eq!(detect("0xdAC17F958D2ee523a2206206994597C13D831ec7"), Some(Chain::Eth));
        assert_eq!(detect("TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t"), Some(Chain::Tron));
        assert_eq!(detect("Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB"), Some(Chain::Sol));
        assert_eq!(detect("hello"), None);
    }
}
