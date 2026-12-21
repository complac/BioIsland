//! Weather for a city you search for. Nothing uses your location: the island
//! shows no weather until you type a city, and only remembers the one you picked.
//! Data: Open-Meteo (free, no key), place names from GeoNames through Open-Meteo.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::json::{self, J};
use crate::net;
use crate::sys;

#[derive(Clone, PartialEq)]
pub struct Place {
    pub name: String,
    pub region: String,
    pub country: String,
    pub lat: f64,
    pub lon: f64,
}

impl Place {
    pub fn label(&self) -> String {
        let mut v = vec![self.name.clone()];
        if !self.region.is_empty() && self.region != self.name {
            v.push(self.region.clone());
        }
        if !self.country.is_empty() {
            v.push(self.country.clone());
        }
        v.join(", ")
    }
}

#[derive(Clone)]
pub struct Day {
    pub date: String,
    pub code: i32,
    pub hi: f64,
    pub lo: f64,
}

#[derive(Clone)]
pub struct Now {
    pub temp: f64,
    pub feels: f64,
    pub humidity: f64,
    pub wind: f64,
    pub code: i32,
    pub day: bool,
    pub days: Vec<Day>,
}

#[derive(Clone, Default)]
pub struct State {
    pub place: Option<Place>,
    pub now: Option<Now>,
    pub fahrenheit: bool,
    pub busy: bool,
    pub results: Vec<Place>,
    pub searched: bool,
    pub error: Option<String>,
    pub fetched: Option<Instant>,
}

pub fn load() -> State {
    let mut st = State { fahrenheit: sys::setting("wx_f").as_deref() == Some("1"), ..Default::default() };
    if let Some(s) = sys::setting("wx_place") {
        let p: Vec<&str> = s.split('|').collect();
        if p.len() == 5 {
            if let (Ok(lat), Ok(lon)) = (p[3].parse(), p[4].parse()) {
                st.place = Some(Place { name: p[0].into(), region: p[1].into(), country: p[2].into(), lat, lon });
            }
        }
    }
    st
}

pub fn save(st: &State) {
    sys::set_setting("wx_f", if st.fahrenheit { "1" } else { "0" });
    if let Some(p) = &st.place {
        let clean = |s: &str| s.replace(['|', '\n', '\r', '='], " ");
        sys::set_setting("wx_place", &format!("{}|{}|{}|{}|{}", clean(&p.name), clean(&p.region), clean(&p.country), p.lat, p.lon));
    }
}

/// (description, symbol) for a WMO weather code.
pub fn describe(code: i32, day: bool) -> (&'static str, &'static str) {
    match code {
        0 => ("Clear", if day { "\u{2600}" } else { "\u{263E}" }),
        1 => ("Mostly clear", if day { "\u{2600}" } else { "\u{263E}" }),
        2 => ("Partly cloudy", "\u{26C5}"),
        3 => ("Cloudy", "\u{2601}"),
        45 | 48 => ("Fog", "\u{2248}"),
        51..=57 => ("Drizzle", "\u{2602}"),
        61..=67 => ("Rain", "\u{2602}"),
        71..=77 => ("Snow", "\u{2744}"),
        80..=82 => ("Showers", "\u{2602}"),
        85 | 86 => ("Snow showers", "\u{2744}"),
        95..=99 => ("Thunderstorm", "\u{26A1}"),
        _ => ("–", "\u{2601}"),
    }
}

fn post(hwnd: isize, msg: u32) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as _)), msg, WPARAM(0), LPARAM(0));
    }
}

/// Look up places matching what was typed.
pub fn search(q: String, hwnd: isize, msg: u32, st: Arc<Mutex<State>>) {
    if let Ok(mut g) = st.lock() {
        g.busy = true;
        g.error = None;
    }
    post(hwnd, msg);
    std::thread::spawn(move || {
        let r = net::get("geocoding-api.open-meteo.com", &format!("/v1/search?name={}&count=6&language=en&format=json", net::enc(q.trim())));
        let res: Result<Vec<Place>, String> = r.and_then(|r| {
            let j = json::parse(&r.body).ok_or("The weather service sent something unexpected")?;
            if r.status != 200 {
                return Err(j.get("reason").str().unwrap_or("The weather service refused the search").to_string());
            }
            Ok(j.get("results")
                .arr()
                .iter()
                .filter_map(|p| {
                    Some(Place {
                        name: p.get("name").str()?.to_string(),
                        region: p.get("admin1").str().unwrap_or("").to_string(),
                        country: p.get("country").str().unwrap_or("").to_string(),
                        lat: p.get("latitude").num()?,
                        lon: p.get("longitude").num()?,
                    })
                })
                .collect())
        });
        if let Ok(mut g) = st.lock() {
            g.busy = false;
            g.searched = true;
            match res {
                Ok(v) => g.results = v,
                Err(e) => {
                    g.results.clear();
                    g.error = Some(e);
                }
            }
        }
        post(hwnd, msg);
    });
}

/// Fetch the current weather and the next days for the chosen place.
pub fn fetch(hwnd: isize, msg: u32, st: Arc<Mutex<State>>) {
    let (place, f) = match st.lock() {
        Ok(mut g) => {
            if g.busy {
                return;
            }
            g.busy = true;
            g.error = None;
            match g.place.clone() {
                Some(p) => (p, g.fahrenheit),
                None => {
                    g.busy = false;
                    return;
                }
            }
        }
        Err(_) => return,
    };
    post(hwnd, msg);
    std::thread::spawn(move || {
        let units = if f { "&temperature_unit=fahrenheit&wind_speed_unit=mph" } else { "" };
        let path = format!(
            "/v1/forecast?latitude={:.4}&longitude={:.4}&current=temperature_2m,relative_humidity_2m,apparent_temperature,weather_code,wind_speed_10m,is_day&daily=weather_code,temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=6{}",
            place.lat, place.lon, units
        );
        let res = net::get("api.open-meteo.com", &path).and_then(|r| {
            let j = json::parse(&r.body).ok_or("The weather service sent something unexpected")?;
            if r.status != 200 {
                return Err(j.get("reason").str().unwrap_or("The weather service didn't answer").to_string());
            }
            parse_now(&j).ok_or_else(|| "The weather service sent something unexpected".to_string())
        });
        if let Ok(mut g) = st.lock() {
            g.busy = false;
            match res {
                Ok(n) => {
                    // only keep it if the place wasn't changed meanwhile
                    if g.place.as_ref() == Some(&place) {
                        g.now = Some(n);
                        g.fetched = Some(Instant::now());
                    }
                }
                Err(e) => g.error = Some(e),
            }
        }
        post(hwnd, msg);
    });
}

fn parse_now(j: &J) -> Option<Now> {
    let c = j.get("current");
    let d = j.get("daily");
    let mut days = Vec::new();
    for (i, t) in d.get("time").arr().iter().enumerate() {
        days.push(Day {
            date: t.str().unwrap_or("").to_string(),
            code: d.get("weather_code").at(i).num().unwrap_or(-1.0) as i32,
            hi: d.get("temperature_2m_max").at(i).num().unwrap_or(f64::NAN),
            lo: d.get("temperature_2m_min").at(i).num().unwrap_or(f64::NAN),
        });
    }
    Some(Now {
        temp: c.get("temperature_2m").num()?,
        feels: c.get("apparent_temperature").num().unwrap_or(f64::NAN),
        humidity: c.get("relative_humidity_2m").num().unwrap_or(f64::NAN),
        wind: c.get("wind_speed_10m").num().unwrap_or(f64::NAN),
        code: c.get("weather_code").num().unwrap_or(-1.0) as i32,
        day: c.get("is_day").num().unwrap_or(1.0) > 0.5,
        days,
    })
}

/// "Mon" for a yyyy-mm-dd date.
pub fn weekday(date: &str) -> &'static str {
    let p: Vec<i32> = date.split('-').filter_map(|x| x.parse().ok()).collect();
    if p.len() != 3 {
        return "";
    }
    let (y, m, d) = (p[0], p[1] as u32, p[2] as u32);
    let w = crate::cal::weekday(y, m, d) as usize;
    ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][w % 7]
}
