//! One sleeping worker lane for built-in fetches and file reads, and one for Quick toggles.
//! Never an async runtime or a periodic poller: the UI sends work only when a visible
//! instance's deadline expires.
use super::model::{Widget, number, string};
use super::switches::{self, Change, Switches};
use glaze_bars::flyouts::{Lane, on_lane};
use glaze_plugin_weather::location::native::Apartment;
use glaze_plugin_weather::{client::OpenMeteo, http::Http, service::Service};
use glaze_widgets::feed;
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub enum Work {
    Activate {
        instance: String,
        generation: u64,
        hit: u32,
        target: String,
    },
    Fetch {
        instance: String,
        generation: u64,
        kind: Widget,
        settings: Map<String, Value>,
    },
    Photo {
        instance: String,
        generation: u64,
        path: PathBuf,
        max: (u32, u32),
    },
    Launch(String),
}
pub enum Answer {
    Activated {
        instance: String,
        generation: u64,
        hit: u32,
        result: Result<(), String>,
    },
    Data {
        instance: String,
        generation: u64,
        result: Result<Value, String>,
    },
    Photo {
        instance: String,
        generation: u64,
        result: Result<glaze_ui::Image, String>,
    },
    /// What Quick toggles' request `ask` read back, and why its change failed.
    Switches {
        instance: String,
        generation: u64,
        ask: u32,
        switches: Switches,
        error: Option<String>,
    },
}
/// Tells the widgets' window that an answer is waiting.
fn wake(window: isize) {
    // SAFETY: wake only; the queue owns all returned data.
    let _ = unsafe { PostMessageW(Some(HWND(window as *mut _)), super::WM_DATA, WPARAM(0), LPARAM(0)) };
}
pub struct Worker {
    tx: Option<mpsc::Sender<Work>>,
    switches: Option<Lane<Option<Apartment>>>,
    rx: mpsc::Receiver<Answer>,
    answers: mpsc::Sender<Answer>,
    window: isize,
    held: Arc<AtomicBool>,
}
impl Worker {
    pub fn new(window: HWND) -> Self {
        let (answers, rx) = mpsc::channel();
        Self {
            tx: None,
            switches: None,
            rx,
            answers,
            window: window.0 as isize,
            held: Arc::new(AtomicBool::new(false)),
        }
    }
    pub fn hold(&self, held: bool) {
        self.held.store(held, Ordering::Relaxed);
    }
    pub fn next(&self) -> Option<Answer> {
        self.rx.try_recv().ok()
    }
    /// Makes `change` for a Quick toggles widget, then reads every switch.
    pub fn switch(&mut self, instance: &str, generation: u64, ask: u32, change: Option<Change>) {
        let (instance, answers, window) = (instance.to_owned(), self.answers.clone(), self.window);
        on_lane(&mut self.switches, "widget-switches", || Apartment::new().ok(), move |_| {
            let (switches, error) = switches::run(change);
            if answers.send(Answer::Switches { instance, generation, ask, switches, error }).is_ok() {
                wake(window);
            }
        });
    }
    pub fn send(&mut self, work: Work) {
        let tx = self.tx.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel::<Work>();
            let answers = self.answers.clone();
            let window = self.window;
            let held = self.held.clone();
            std::thread::Builder::new()
                .name("widget-data".into())
                .spawn(move || {
                    let _apartment = Apartment::new().ok();
                    let weather = Service::new(OpenMeteo::new(), Duration::from_secs(600));
                    if let Ok(data_dir) = glaze_widgets::files::user("plugin-data/weather") {
                        let _ = weather.initialize(&json!({"dataDir":data_dir}));
                    }
                    let http = Http::new(Duration::from_secs(8));
                    for work in rx {
                        let answer = match work {
                            Work::Activate {
                                instance,
                                generation,
                                hit,
                                target,
                            } => Answer::Activated {
                                instance,
                                generation,
                                hit,
                                result: launch(&target),
                            },
                            Work::Fetch {
                                instance,
                                generation,
                                kind,
                                settings,
                            } => {
                                let result = if held.load(Ordering::Relaxed) {
                                    Err("Paused".into())
                                } else {
                                    match kind {
                                        Widget::Weather => fetch_weather(&weather, &settings),
                                        Widget::Crypto => fetch_crypto(&http, &settings),
                                        Widget::Rss => fetch_rss(&http, &settings),
                                        _ => Err("unsupported fetch".into()),
                                    }
                                };
                                Answer::Data {
                                    instance,
                                    generation,
                                    result,
                                }
                            }
                            Work::Photo {
                                instance,
                                generation,
                                path,
                                max,
                            } => {
                                let result = std::fs::metadata(&path)
                                    .map_err(|e| e.to_string())
                                    .and_then(|m| {
                                        if m.len() > glaze_widgets::pick::MAX_BYTES {
                                            Err("Photo exceeds 64 MB".into())
                                        } else {
                                            crate::bitmap::decode(&path, max, 32768)
                                                .map(|(image, _)| image).map_err(|e| e.to_string())
                                        }
                                    });
                                Answer::Photo {
                                    instance,
                                    generation,
                                    result,
                                }
                            }
                            Work::Launch(target) => {
                                if let Err(error) = launch(&target) {
                                    log::warn!("{error}");
                                }
                                continue;
                            }
                        };
                        if answers.send(answer).is_err() {
                            break;
                        }
                        wake(window);
                    }
                })
                .expect("widget worker");
            tx
        });
        let _ = tx.send(work);
    }
}
fn fetch_weather(
    service: &Service<OpenMeteo>,
    settings: &Map<String, Value>,
) -> Result<Value, String> {
    let mut params = Map::new();
    params.insert(
        "units".into(),
        Value::from(string(settings, "units", "metric")),
    );
    match settings.get("city") {
        Some(Value::Object(place)) if place.get("lat").and_then(Value::as_f64).is_some() => {
            params.extend(place.clone())
        }
        Some(Value::Object(place)) => {
            if let Some(name) = place.get("name") {
                params.insert("city".into(), name.clone());
            }
        }
        Some(Value::String(city)) if !city.is_empty() => {
            params.insert("city".into(), json!(city));
        }
        _ => {}
    }
    params.insert("days".into(), json!(7));
    let params = Value::Object(params);
    let current = service.call("current", &params).map_err(|e| e.message)?;
    let forecast = service.call("forecast", &params).map_err(|e| e.message)?;
    Ok(json!({"for": weather_for(settings), "at": super::time::epoch_ms(), "current":current,"forecast":forecast}))
}
/// The place and units a forecast was asked for: a kept one is only shown for the same.
pub fn weather_for(settings: &Map<String, Value>) -> Value {
    json!([settings.get("city"), string(settings, "units", "metric")])
}
fn fetch_crypto(http: &Http, settings: &Map<String, Value>) -> Result<Value, String> {
    let ids: Vec<_> = settings
        .get("coins")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| c["id"].as_str())
        .take(6)
        .collect();
    if ids.is_empty() {
        return Ok(json!({"coins":[]}));
    }
    let currency = string(settings, "currency", "usd");
    let market: Vec<Value> = http
        .get("https://api.coingecko.com/api/v3/coins/markets")
        .query("ids", ids.join(","))
        .query("vs_currency", currency)
        .json()?;
    // In the person's own order, each with the symbol it is traded under.
    let coins: Vec<_> = ids
        .iter()
        .filter_map(|id| {
            let coin = market.iter().find(|coin| coin["id"] == **id)?;
            Some(json!({
                "id": id, "symbol": coin["symbol"], "name": coin["name"],
                "price": coin["current_price"].as_f64()?, "change": coin["price_change_percentage_24h"],
            }))
        })
        .collect();
    Ok(json!({"key": format!("{}|{currency}", ids.join(",")), "at": super::time::epoch_ms(), "coins": coins}))
}
fn fetch_rss(http: &Http, settings: &Map<String, Value>) -> Result<Value, String> {
    let urls: Vec<_> = settings
        .get("feeds")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v["url"].as_str())
        .take(8)
        .collect();
    let mut items = Vec::new();
    let mut errors = Vec::new();
    for url in &urls {
        let result = http
            .get(url)
            .bytes()
            .and_then(|bytes| String::from_utf8(bytes).map_err(|e| e.to_string()))
            .and_then(|xml| feed::parse(&xml).map_err(|e| e.to_string()));
        match result {
            Ok(feed) => {
                for entry in feed.entries {
                    items.push(json!({"title":entry.title,"link":entry.link,"source":feed.title.as_deref().unwrap_or(url),"published":entry.published,"summary":entry.summary}));
                }
            }
            Err(error) => errors.push(json!({"url":url,"message":error})),
        }
    }
    if items.is_empty() && !errors.is_empty() {
        return Err("Could not reach your feeds".into());
    }
    items.sort_by_key(|i| std::cmp::Reverse(i["published"].as_i64().unwrap_or(0)));
    deduplicate(&mut items);
    items.truncate(number(settings, "maxItems", 12.0).clamp(3.0, 30.0) as usize);
    Ok(json!({"key":urls.join("|"),"items":items,"errors":errors,"at":super::time::epoch_ms()}))
}
fn launch(target: &str) -> Result<(), String> {
    if let Some((app, page)) = glaze_config::programs::Program::in_place_of(target)
        && glaze_bars::system::open_app(app, page.as_slice())
    {
        return Ok(());
    }
    glaze_desktop::opening::open("open", target, None, None).map_err(|e| format!("Could not open {target}: {}", e.message()))
}

fn deduplicate(items: &mut Vec<Value>) {
    let mut seen = std::collections::HashSet::new();
    items.retain(|item| {
        seen.insert((
            item["link"].as_str().unwrap_or("").to_owned(),
            item["title"].as_str().unwrap_or("").to_owned(),
        ))
    });
}
