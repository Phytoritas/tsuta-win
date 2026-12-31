//! The weather of one city from Open-Meteo.com. Nothing is asked for until the user chose a city, and only the
//! coordinates of that city leave this PC. The data are free for private use under CC BY 4.0, so the menu names
//! their source.

use crate::{web, words};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tsuta_index::{Date, Moment};
use tsuta_ui::icons::Icon;
use windows::core::w;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct City {
    pub name: String,
    pub latitude: f32,
    pub longitude: f32,
}

/// A city to choose from.
pub struct Known {
    korean: &'static str,
    english: &'static str,
    latitude: f32,
    longitude: f32,
}

const fn known(korean: &'static str, english: &'static str, latitude: f32, longitude: f32) -> Known {
    Known { korean, english, latitude, longitude }
}

/// Others can be written into settings.json.
pub const CITIES: [Known; 18] = [
    known("서울", "Seoul", 37.57, 126.98),
    known("부산", "Busan", 35.18, 129.08),
    known("인천", "Incheon", 37.46, 126.71),
    known("대구", "Daegu", 35.87, 128.6),
    known("대전", "Daejeon", 36.35, 127.38),
    known("광주", "Gwangju", 35.16, 126.85),
    known("울산", "Ulsan", 35.54, 129.31),
    known("세종", "Sejong", 36.48, 127.29),
    known("수원", "Suwon", 37.26, 127.03),
    known("춘천", "Chuncheon", 37.88, 127.73),
    known("강릉", "Gangneung", 37.75, 128.88),
    known("청주", "Cheongju", 36.64, 127.49),
    known("천안", "Cheonan", 36.82, 127.11),
    known("전주", "Jeonju", 35.82, 127.15),
    known("목포", "Mokpo", 34.81, 126.39),
    known("포항", "Pohang", 36.02, 129.34),
    known("창원", "Changwon", 35.23, 128.68),
    known("제주", "Jeju", 33.5, 126.53),
];

impl City {
    /// Its name in the language of the program, when it is one of the known ones.
    pub fn translate(&mut self) {
        let is_here = |known: &&Known| (known.latitude, known.longitude) == (self.latitude, self.longitude);
        if let Some(known) = CITIES.iter().find(is_here) {
            self.name = known.name().to_owned();
        }
    }
}

impl Known {
    pub fn name(&self) -> &'static str {
        words::either(self.korean, self.english)
    }

    pub fn city(&self) -> City {
        City { name: self.name().to_owned(), latitude: self.latitude, longitude: self.longitude }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sky {
    Clear,
    /// Clear at night.
    Night,
    Cloudy,
    Overcast,
    Fog,
    Rain,
    Snow,
    Storm,
}

impl Sky {
    /// From the WMO code of the service.
    fn of(code: u64, day: bool) -> Sky {
        match code {
            0 | 1 if day => Sky::Clear,
            0 | 1 => Sky::Night,
            2 => Sky::Cloudy,
            45 | 48 => Sky::Fog,
            51..=67 | 80..=82 => Sky::Rain,
            71..=77 | 85 | 86 => Sky::Snow,
            95..=99 => Sky::Storm,
            _ => Sky::Overcast,
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Sky::Clear => Icon::Sunny,
            Sky::Night => Icon::Moon,
            Sky::Cloudy | Sky::Overcast | Sky::Fog => Icon::Cloud,
            Sky::Rain | Sky::Storm => Icon::Rain,
            Sky::Snow => Icon::Snow,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Sky::Clear | Sky::Night => words::clear(),
            Sky::Cloudy => words::partly(),
            Sky::Overcast => words::overcast(),
            Sky::Fog => words::fog(),
            Sky::Rain => words::rain(),
            Sky::Snow => words::snow(),
            Sky::Storm => words::storm(),
        }
    }

    fn is_wet(self) -> bool {
        matches!(self, Sky::Rain | Sky::Snow | Sky::Storm)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hour {
    /// Hours since midnight, 24 and more for tomorrow.
    pub hour: u16,
    pub sky: Sky,
    pub degrees: i32,
    pub feels: i32,
}

/// What the screens show.
#[derive(Clone, Debug, PartialEq)]
pub struct Weather {
    pub city: String,
    pub now: Hour,
    /// Now and five more, three hours apart.
    pub hours: Vec<Hour>,
    /// One sentence about the hours to come.
    pub outlook: String,
    /// None while only an old answer without them is there.
    pub day: Option<DayFacts>,
}

/// What is worth knowing about today.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DayFacts {
    pub high: i32,
    pub low: i32,
    /// In percent, and in kilometres per hour. Both were measured with the last answer.
    pub humidity: u8,
    pub wind: u16,
    /// Minutes since midnight.
    pub sunrise: u16,
    pub sunset: u16,
}

/// A day of the forecast.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Daily {
    high: f32,
    low: f32,
    sunrise: u16,
    sunset: u16,
}

/// An answer of the service, as it is kept on the disk.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Forecast {
    city: City,
    /// Seconds since 1970.
    asked: u64,
    /// The day the hours begin with.
    date: (i32, u8, u8),
    current: (Sky, f32, f32),
    /// Every hour from midnight on.
    hours: Vec<(Sky, f32, f32)>,
    #[serde(default)]
    days: Vec<Daily>,
    /// Humidity and wind.
    #[serde(default)]
    air: Option<(f32, f32)>,
}

/// How long an answer is good for.
const FRESH: Duration = Duration::from_secs(30 * 60);
const FILE: &str = "weather.json";

pub(crate) fn seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

impl Forecast {
    /// Another language was chosen.
    pub fn translate(&mut self) {
        self.city.translate();
    }

    pub fn is_for(&self, city: &City) -> bool {
        self.city == *city
    }

    pub fn is_fresh(&self, city: &City) -> bool {
        self.is_for(city) && seconds().saturating_sub(self.asked) < FRESH.as_secs()
    }

    /// The weather at a moment. None when the forecast does not reach that far.
    pub fn at(&self, now: Moment) -> Option<Weather> {
        let begin = Date::new(self.date.0, self.date.1, self.date.2)?;
        let passed = usize::try_from(now.date.days() - begin.days()).ok()? * 24;
        let this = usize::from(now.minute / 60);
        let hour = |hour: usize| {
            let (sky, degrees, feels) = *self.hours.get(passed + hour)?;
            Some(Hour { hour: hour as u16, sky, degrees: degrees.round() as i32, feels: feels.round() as i32 })
        };
        let recent = seconds().saturating_sub(self.asked) < 2 * FRESH.as_secs();
        let (sky, degrees, feels) = self.current;
        let measured = Hour { hour: this as u16, sky, degrees: degrees.round() as i32, feels: feels.round() as i32 };
        let expected = hour(this)?;
        let first = if recent { measured } else { expected };
        let hours: Vec<Hour> = std::iter::once(first).chain((1..6).filter_map(|step| hour(this + step * 3))).collect();
        let ahead: Vec<Hour> = std::iter::once(first).chain((1..15).filter_map(|step| hour(this + step))).collect();
        let day = self.days.get(passed / 24).zip(self.air).map(|(day, (humidity, wind))| DayFacts {
            high: day.high.round() as i32,
            low: day.low.round() as i32,
            humidity: humidity.round() as u8,
            wind: wind.round() as u16,
            sunrise: day.sunrise,
            sunset: day.sunset,
        });
        Some(Weather { city: self.city.name.clone(), now: first, hours, outlook: outlook(&ahead), day })
    }
}

/// Rain or snow in the hours to come, or none.
fn outlook(ahead: &[Hour]) -> String {
    let Some(first) = ahead.iter().position(|hour| hour.sky.is_wet()) else {
        let clear = ahead.iter().filter(|hour| matches!(hour.sky, Sky::Clear | Sky::Night)).count();
        return words::dry(clear * 2 > ahead.len()).to_owned();
    };
    let thing = if ahead[first].sky == Sky::Snow { words::snow() } else { words::rain() };
    // An hour without rain in between is still the same rain.
    let last = ahead.iter().rposition(|hour| hour.sky.is_wet()).unwrap_or(first);
    let until = (last + 1 < ahead.len()).then(|| ahead[last].hour);
    words::wet(thing, (first > 0).then(|| ahead[first].hour), until)
}

/// What was asked for last time. Reads a file.
pub fn kept(home: &Path) -> Option<Forecast> {
    serde_json::from_slice(&std::fs::read(home.join(FILE)).ok()?).ok()
}

/// Asks the service on a thread of its own and keeps the answer in a file.
pub fn ask(home: PathBuf, city: City, answer: impl FnOnce(Option<Forecast>) + Send + 'static) {
    let work = move || {
        let forecast = fetch(&city).and_then(|text| read(&text, city));
        if let Some(bytes) = forecast.as_ref().and_then(|forecast| serde_json::to_vec(forecast).ok()) {
            let _ = std::fs::create_dir_all(&home).and_then(|()| std::fs::write(home.join(FILE), bytes));
        }
        answer(forecast);
    };
    let _ = std::thread::Builder::new().name("weather".to_owned()).stack_size(512 * 1024).spawn(work);
}

fn read(text: &[u8], city: City) -> Option<Forecast> {
    let whole: serde_json::Value = serde_json::from_slice(text).ok()?;
    let number = |value: &serde_json::Value| Some(value.as_f64()? as f32);
    let sky = |code: &serde_json::Value, day: &serde_json::Value| Some(Sky::of(code.as_u64()?, day.as_u64()? == 1));
    let now = whole.get("current")?;
    let current =
        (sky(&now["weather_code"], &now["is_day"])?, number(&now["temperature_2m"])?, number(&now["apparent_temperature"])?);
    let list = whole.get("hourly")?;
    let row = |index: usize| {
        let at = |name: &str| list.get(name)?.get(index);
        Some((sky(at("weather_code")?, at("is_day")?)?, number(at("temperature_2m")?)?, number(at("apparent_temperature")?)?))
    };
    let hours: Vec<_> = (0..).map_while(row).collect();
    let air = number(&now["relative_humidity_2m"]).zip(number(&now["wind_speed_10m"]));
    let daily = |index: usize| {
        let at = |name: &str| whole.get("daily")?.get(name)?.get(index);
        let minute = |name: &str| {
            let (hour, minute) = at(name)?.as_str()?.split_once('T')?.1.split_once(':')?;
            Some(hour.parse::<u16>().ok()? * 60 + minute.parse::<u16>().ok()?)
        };
        Some(Daily {
            high: number(at("temperature_2m_max")?)?,
            low: number(at("temperature_2m_min")?)?,
            sunrise: minute("sunrise")?,
            sunset: minute("sunset")?,
        })
    };
    let days = (0..).map_while(daily).collect();
    let day = list.get("time")?.get(0)?.as_str()?;
    let mut parts = day.split('T').next()?.split('-');
    let date = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    Date::new(date.0, date.1, date.2)?;
    (!hours.is_empty()).then_some(Forecast { city, asked: seconds(), date, current, hours, days, air })
}

fn fetch(city: &City) -> Option<Vec<u8>> {
    let fields = "temperature_2m,apparent_temperature,weather_code,is_day";
    let path = format!(
        "/v1/forecast?latitude={:.2}&longitude={:.2}&current={fields},relative_humidity_2m,wind_speed_10m&hourly={fields}\
         &daily=temperature_2m_max,temperature_2m_min,sunrise,sunset&forecast_days=3&timezone=auto",
        city.latitude, city.longitude
    );
    web::get(w!("api.open-meteo.com"), &path, 256 * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trellis_words::Language;

    fn answer() -> Vec<u8> {
        let hour = |hour: usize| match hour {
            0..17 => (1, 9.4),
            17 | 18 => (3, 7.6),
            19..24 => (61, 4.0),
            _ => (3, 2.0),
        };
        let list = |pick: &dyn Fn(usize) -> String| (0..72).map(pick).collect::<Vec<_>>().join(",");
        let times = list(&|at| format!("\"2026-12-{:02}T{:02}:00\"", 24 + at / 24, at % 24));
        let codes = list(&|at| hour(at).0.to_string());
        let degrees = list(&|at| hour(at).1.to_string());
        let feels = list(&|at| (hour(at).1 - 2.0).to_string());
        let days = list(&|at| u8::from((7..18).contains(&(at % 24))).to_string());
        let current = r#""current":{"temperature_2m":9.2,"apparent_temperature":7.1,"weather_code":0,"is_day":1,"relative_humidity_2m":48,"wind_speed_10m":7.2}"#;
        let daily = r#""daily":{"temperature_2m_max":[9.4,3.1],"temperature_2m_min":[2.0,-1.2],"sunrise":["2026-12-24T07:43","2026-12-25T07:44"],"sunset":["2026-12-24T17:20","2026-12-25T17:21"]}"#;
        format!(
            r#"{{{current},{daily},"hourly":{{"time":[{times}],"weather_code":[{codes}],"temperature_2m":[{degrees}],"apparent_temperature":[{feels}],"is_day":[{days}]}}}}"#
        )
        .into_bytes()
    }

    #[test]
    fn an_answer_becomes_the_weather_of_the_sheet() {
        let _turn = words::speak(Language::Korean);
        let forecast = read(&answer(), CITIES[0].city()).unwrap();
        let now = Moment { date: Date { year: 2026, month: 12, day: 24 }, minute: 14 * 60 + 24 };
        let weather = forecast.at(now).unwrap();
        assert_eq!((weather.now.degrees, weather.now.feels, weather.now.sky), (9, 7, Sky::Clear));
        assert_eq!(weather.hours.iter().map(|hour| hour.hour).collect::<Vec<_>>(), [14, 17, 20, 23, 26, 29]);
        assert_eq!(weather.outlook, "저녁부터 밤까지 비가 와요");
        assert_eq!(weather.day, Some(DayFacts { high: 9, low: 2, humidity: 48, wind: 7, sunrise: 463, sunset: 1040 }));
        // The next day is still known, a week later it is not.
        assert!(forecast.at(Moment { date: now.date.plus(1), ..now }).is_some());
        assert_eq!(forecast.at(Moment { date: now.date.plus(7), ..now }), None);
        assert!(read(b"{}", CITIES[0].city()).is_none());
    }

    /// Asks the real service for Seoul.
    #[test]
    #[ignore = "needs the internet"]
    fn the_service_answers() {
        let forecast = read(&fetch(&CITIES[0].city()).unwrap(), CITIES[0].city()).unwrap();
        assert_eq!((forecast.hours.len(), forecast.days.len()), (72, 3));
        assert!(forecast.air.is_some());
    }
}
