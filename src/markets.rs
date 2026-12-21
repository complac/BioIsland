//! Prices for the Markets card: gold (per gram of 21k), NVIDIA, Apple and
//! Google, with the change since the previous close. Data comes from Yahoo
//! Finance's public chart endpoint (stocks are delayed about 15 minutes) and is
//! only fetched while you're looking at the island, at most every 5 minutes.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const TROY_OUNCE_GRAMS: f64 = 31.103_476_8;
/// 21 karat = 21/24 pure gold
pub const K21: f64 = 21.0 / 24.0;

pub struct Ticker {
    pub symbol: &'static str,
    pub name: &'static str,
}

pub const TICKERS: [Ticker; 4] = [
    Ticker { symbol: "GC%3DF", name: "Gold 21k /g" },
    Ticker { symbol: "NVDA", name: "NVIDIA" },
    Ticker { symbol: "AAPL", name: "Apple" },
    Ticker { symbol: "GOOGL", name: "Google" },
];

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Price {
    pub price: f64,
    pub prev: f64,
}

impl Price {
    pub fn change_pct(&self) -> f64 {
        if self.prev > 0.0 {
            (self.price - self.prev) / self.prev * 100.0
        } else {
            0.0
        }
    }
}

#[derive(Clone, Default)]
pub struct Board {
    pub prices: [Option<Price>; 4],
    pub fetched: Option<Instant>,
    pub busy: bool,
    pub failed: bool,
}

pub fn refresh(force: bool, hwnd: isize, msg: u32, board: Arc<Mutex<Board>>) {
    {
        let Ok(mut b) = board.lock() else { return };
        let fresh = b.fetched.map(|t| t.elapsed() < Duration::from_secs(300)).unwrap_or(false);
        if b.busy || (fresh && !force) {
            return;
        }
        b.busy = true;
    }
    std::thread::spawn(move || {
        let mut out: [Option<Price>; 4] = [None; 4];
        for (i, t) in TICKERS.iter().enumerate() {
            let path = format!("/v8/finance/chart/{}?range=1d&interval=1d", t.symbol);
            let body = unsafe {
                crate::quotes::http_get_ua("query1.finance.yahoo.com", &path, "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36")
            };
            if let Some(p) = body.as_deref().and_then(parse) {
                out[i] = Some(if i == 0 {
                    // gold futures are quoted in USD per troy ounce of pure gold
                    let g = |v: f64| v / TROY_OUNCE_GRAMS * K21;
                    Price { price: g(p.price), prev: g(p.prev) }
                } else {
                    p
                });
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        if let Ok(mut b) = board.lock() {
            let any = out.iter().any(|p| p.is_some());
            b.failed = !any;
            for (slot, p) in b.prices.iter_mut().zip(out) {
                if p.is_some() {
                    *slot = p;
                }
            }
            b.fetched = Some(Instant::now());
            b.busy = false;
        }
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as _)), msg, WPARAM(0), LPARAM(0));
        }
    });
}

fn num_after(json: &str, key: &str) -> Option<f64> {
    let k = format!("\"{}\":", key);
    let i = json.find(&k)? + k.len();
    let rest = json[i..].trim_start();
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == 'e' || c == 'E' || c == '+')).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

fn parse(json: &str) -> Option<Price> {
    let price = num_after(json, "regularMarketPrice")?;
    let prev = num_after(json, "previousClose").or_else(|| num_after(json, "chartPreviousClose")).unwrap_or(0.0);
    (price > 0.0).then_some(Price { price, prev })
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_meta() {
        let j = r#"{"chart":{"result":[{"meta":{"currency":"USD","symbol":"NVDA","regularMarketPrice":181.5,"chartPreviousClose":178.0,"previousClose":179.25}}]}}"#;
        let p = super::parse(j).unwrap();
        assert_eq!(p.price, 181.5);
        assert_eq!(p.prev, 179.25);
    }
}
