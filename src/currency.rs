//! Exchange rates from ExchangeRate-API's free open endpoint
//! (https://open.er-api.com/v6/latest/USD): about 160 currencies, JOD included,
//! updated once a day. Rates are cached on disk and refreshed at most every 12 hours,
//! as the provider asks. Their terms require the "Rates By Exchange Rate API" credit,
//! which the converter shows.

use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

#[derive(Clone, Default)]
pub struct Rates {
    /// units of each currency per 1 USD
    pub per_usd: Vec<(String, f64)>,
    /// when the provider last updated the rates (unix seconds)
    pub updated: u64,
    /// when we fetched them (unix seconds)
    pub fetched: u64,
}

impl Rates {
    pub fn get(&self, code: &str) -> Option<f64> {
        self.per_usd.iter().find(|(c, _)| c == code).map(|(_, r)| *r)
    }
    pub fn convert(&self, amount: f64, from: &str, to: &str) -> Option<f64> {
        let f = self.get(from)?;
        let t = self.get(to)?;
        (f > 0.0).then(|| amount / f * t)
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn cache_path() -> Option<std::path::PathBuf> {
    let mut p = std::path::PathBuf::from(std::env::var_os("APPDATA")?);
    p.push("BioIsland");
    p.push("rates.json");
    Some(p)
}

pub fn load_cache() -> Rates {
    let Some(p) = cache_path() else { return Rates::default() };
    let Ok(s) = std::fs::read_to_string(&p) else { return Rates::default() };
    let mut r = parse(&s).unwrap_or_default();
    r.fetched = std::fs::metadata(&p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    r
}

/// Refresh in the background if the cached rates are older than 12 hours.
pub fn refresh_if_stale(current: &Rates, busy: Arc<Mutex<bool>>, hwnd: isize, msg: u32, out: Arc<Mutex<Rates>>) {
    if now().saturating_sub(current.fetched) < 12 * 3600 && !current.per_usd.is_empty() {
        return;
    }
    {
        let Ok(mut b) = busy.lock() else { return };
        if *b {
            return;
        }
        *b = true;
    }
    std::thread::spawn(move || {
        let body = unsafe { crate::quotes::http_get("open.er-api.com", "/v6/latest/USD") };
        if let Some(body) = body {
            if let Some(mut r) = parse(&body) {
                r.fetched = now();
                if let Some(p) = cache_path() {
                    if let Some(d) = p.parent() {
                        let _ = std::fs::create_dir_all(d);
                    }
                    let _ = std::fs::write(p, &body);
                }
                if let Ok(mut g) = out.lock() {
                    *g = r;
                }
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as _)), msg, WPARAM(0), LPARAM(0));
                }
            }
        }
        if let Ok(mut b) = busy.lock() {
            *b = false;
        }
    });
}

/// Reads `time_last_update_unix` and the `rates` object from the JSON response.
pub fn parse(json: &str) -> Option<Rates> {
    if !json.contains("\"result\":\"success\"") && !json.contains("\"result\": \"success\"") {
        return None;
    }
    let updated = json
        .find("\"time_last_update_unix\"")
        .and_then(|i| {
            let rest = &json[i + 23..];
            let rest = rest.trim_start_matches([':', ' ']);
            let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
            rest[..end].parse().ok()
        })
        .unwrap_or(0);
    let start = json.find("\"rates\"")?;
    let body = &json[start..];
    let open = body.find('{')?;
    let close = body.find('}')?;
    let mut per_usd = Vec::new();
    for part in body[open + 1..close].split(',') {
        let Some((k, v)) = part.split_once(':') else { continue };
        let code = k.trim().trim_matches('"').to_string();
        if let Ok(v) = v.trim().parse::<f64>() {
            if code.len() == 3 && v > 0.0 {
                per_usd.push((code, v));
            }
        }
    }
    (!per_usd.is_empty()).then_some(Rates { per_usd, updated, fetched: 0 })
}

pub fn name(code: &str) -> &'static str {
    NAMES.iter().find(|(c, _)| *c == code).map(|(_, n)| *n).unwrap_or("")
}

/// Two decimals with thousands separators, for prices.
pub fn money_2(v: f64) -> String {
    let s = format!("{:.2}", v);
    let (int, frac) = s.split_once('.').unwrap_or((&s, "00"));
    let mut out = String::new();
    for (i, ch) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    format!("{}.{}", out, frac)
}

/// Readable amount: thousands separators, more decimals for small values.
pub fn money(v: f64) -> String {
    let decimals = if v.abs() >= 100.0 {
        2
    } else if v.abs() >= 1.0 {
        3
    } else {
        5
    };
    let s = format!("{:.*}", decimals, v);
    let (int, frac) = s.split_once('.').unwrap_or((&s, ""));
    let neg = int.starts_with('-');
    let digits = int.trim_start_matches('-');
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    let frac = frac.trim_end_matches('0');
    let mut r = if neg { format!("-{}", out) } else { out };
    if !frac.is_empty() {
        r.push('.');
        r.push_str(frac);
    }
    r
}

pub const NAMES: [(&str, &str); 162] = [
    ("AED", "UAE Dirham"),
    ("AFN", "Afghan Afghani"),
    ("ALL", "Albanian Lek"),
    ("AMD", "Armenian Dram"),
    ("ANG", "Netherlands Antillian Guilder"),
    ("AOA", "Angolan Kwanza"),
    ("ARS", "Argentine Peso"),
    ("AUD", "Australian Dollar"),
    ("AWG", "Aruban Florin"),
    ("AZN", "Azerbaijani Manat"),
    ("BAM", "Bosnia and Herzegovina Mark"),
    ("BBD", "Barbados Dollar"),
    ("BDT", "Bangladeshi Taka"),
    ("BGN", "Bulgarian Lev"),
    ("BHD", "Bahraini Dinar"),
    ("BIF", "Burundian Franc"),
    ("BMD", "Bermudian Dollar"),
    ("BND", "Brunei Dollar"),
    ("BOB", "Bolivian Boliviano"),
    ("BRL", "Brazilian Real"),
    ("BSD", "Bahamian Dollar"),
    ("BTN", "Bhutanese Ngultrum"),
    ("BWP", "Botswana Pula"),
    ("BYN", "Belarusian Ruble"),
    ("BZD", "Belize Dollar"),
    ("CAD", "Canadian Dollar"),
    ("CDF", "Congolese Franc"),
    ("CHF", "Swiss Franc"),
    ("CLF", "Chilean Unidad de Fomento"),
    ("CLP", "Chilean Peso"),
    ("CNH", "Offshore Chinese Renminbi"),
    ("CNY", "Chinese Renminbi"),
    ("COP", "Colombian Peso"),
    ("CRC", "Costa Rican Colon"),
    ("CUP", "Cuban Peso"),
    ("CVE", "Cape Verdean Escudo"),
    ("CZK", "Czech Koruna"),
    ("DJF", "Djiboutian Franc"),
    ("DKK", "Danish Krone"),
    ("DOP", "Dominican Peso"),
    ("DZD", "Algerian Dinar"),
    ("EGP", "Egyptian Pound"),
    ("ERN", "Eritrean Nakfa"),
    ("ETB", "Ethiopian Birr"),
    ("EUR", "Euro"),
    ("FJD", "Fiji Dollar"),
    ("FKP", "Falkland Islands Pound"),
    ("FOK", "Faroese Króna"),
    ("GBP", "Pound Sterling"),
    ("GEL", "Georgian Lari"),
    ("GGP", "Guernsey Pound"),
    ("GHS", "Ghanaian Cedi"),
    ("GIP", "Gibraltar Pound"),
    ("GMD", "Gambian Dalasi"),
    ("GNF", "Guinean Franc"),
    ("GTQ", "Guatemalan Quetzal"),
    ("GYD", "Guyanese Dollar"),
    ("HKD", "Hong Kong Dollar"),
    ("HNL", "Honduran Lempira"),
    ("HRK", "Croatian Kuna"),
    ("HTG", "Haitian Gourde"),
    ("HUF", "Hungarian Forint"),
    ("IDR", "Indonesian Rupiah"),
    ("ILS", "Israeli New Shekel"),
    ("IMP", "Manx Pound"),
    ("INR", "Indian Rupee"),
    ("IQD", "Iraqi Dinar"),
    ("ISK", "Icelandic Króna"),
    ("JEP", "Jersey Pound"),
    ("JMD", "Jamaican Dollar"),
    ("JOD", "Jordanian Dinar"),
    ("JPY", "Japanese Yen"),
    ("KES", "Kenyan Shilling"),
    ("KGS", "Kyrgyzstani Som"),
    ("KHR", "Cambodian Riel"),
    ("KID", "Kiribati Dollar"),
    ("KMF", "Comorian Franc"),
    ("KRW", "South Korean Won"),
    ("KWD", "Kuwaiti Dinar"),
    ("KYD", "Cayman Islands Dollar"),
    ("KZT", "Kazakhstani Tenge"),
    ("LAK", "Lao Kip"),
    ("LBP", "Lebanese Pound"),
    ("LKR", "Sri Lanka Rupee"),
    ("LRD", "Liberian Dollar"),
    ("LSL", "Lesotho Loti"),
    ("LYD", "Libyan Dinar"),
    ("MAD", "Moroccan Dirham"),
    ("MDL", "Moldovan Leu"),
    ("MGA", "Malagasy Ariary"),
    ("MKD", "Macedonian Denar"),
    ("MMK", "Burmese Kyat"),
    ("MNT", "Mongolian Tögrög"),
    ("MOP", "Macanese Pataca"),
    ("MRU", "Mauritanian Ouguiya"),
    ("MUR", "Mauritian Rupee"),
    ("MVR", "Maldivian Rufiyaa"),
    ("MWK", "Malawian Kwacha"),
    ("MXN", "Mexican Peso"),
    ("MYR", "Malaysian Ringgit"),
    ("MZN", "Mozambican Metical"),
    ("NAD", "Namibian Dollar"),
    ("NGN", "Nigerian Naira"),
    ("NIO", "Nicaraguan Córdoba"),
    ("NOK", "Norwegian Krone"),
    ("NPR", "Nepalese Rupee"),
    ("NZD", "New Zealand Dollar"),
    ("OMR", "Omani Rial"),
    ("PAB", "Panamanian Balboa"),
    ("PEN", "Peruvian Sol"),
    ("PGK", "Papua New Guinean Kina"),
    ("PHP", "Philippine Peso"),
    ("PKR", "Pakistani Rupee"),
    ("PLN", "Polish Złoty"),
    ("PYG", "Paraguayan Guaraní"),
    ("QAR", "Qatari Riyal"),
    ("RON", "Romanian Leu"),
    ("RSD", "Serbian Dinar"),
    ("RUB", "Russian Ruble"),
    ("RWF", "Rwandan Franc"),
    ("SAR", "Saudi Riyal"),
    ("SBD", "Solomon Islands Dollar"),
    ("SCR", "Seychellois Rupee"),
    ("SDG", "Sudanese Pound"),
    ("SEK", "Swedish Krona"),
    ("SGD", "Singapore Dollar"),
    ("SHP", "Saint Helena Pound"),
    ("SLE", "Sierra Leonean Leone"),
    ("SOS", "Somali Shilling"),
    ("SRD", "Surinamese Dollar"),
    ("SSP", "South Sudanese Pound"),
    ("STN", "São Tomé and Príncipe Dobra"),
    ("SYP", "Syrian Pound"),
    ("SZL", "Eswatini Lilangeni"),
    ("THB", "Thai Baht"),
    ("TJS", "Tajikistani Somoni"),
    ("TMT", "Turkmenistan Manat"),
    ("TND", "Tunisian Dinar"),
    ("TOP", "Tongan Paʻanga"),
    ("TRY", "Turkish Lira"),
    ("TTD", "Trinidad and Tobago Dollar"),
    ("TVD", "Tuvaluan Dollar"),
    ("TWD", "New Taiwan Dollar"),
    ("TZS", "Tanzanian Shilling"),
    ("UAH", "Ukrainian Hryvnia"),
    ("UGX", "Ugandan Shilling"),
    ("USD", "United States Dollar"),
    ("UYU", "Uruguayan Peso"),
    ("UZS", "Uzbekistani So'm"),
    ("VES", "Venezuelan Bolívar Soberano"),
    ("VND", "Vietnamese Đồng"),
    ("VUV", "Vanuatu Vatu"),
    ("WST", "Samoan Tālā"),
    ("XAF", "Central African CFA Franc"),
    ("XCD", "East Caribbean Dollar"),
    ("XDR", "Special Drawing Rights"),
    ("XOF", "West African CFA franc"),
    ("XPF", "CFP Franc"),
    ("YER", "Yemeni Rial"),
    ("ZAR", "South African Rand"),
    ("ZMW", "Zambian Kwacha"),
    ("ZWL", "Zimbabwean Dollar"),
];
