//! PS3.5 §6.2 and PS3.3 §C.12.1.1.8.
use crate::{modality::invalid, tag, Dataset, DicosError, Element, Tag, Value, Vr};

fn offset(s: &str) -> Option<i16> {
    let [sign @ (b'+' | b'-'), digits @ ..] = s.as_bytes() else {
        return None;
    };
    if digits.len() != 4 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let hhmm = s[1..].parse::<i16>().ok()?;
    if hhmm % 100 >= 60 || (*sign == b'-' && hhmm == 0) {
        return None;
    }
    let minutes = hhmm / 100 * 60 + hhmm % 100;
    let signed = if *sign == b'-' { -minutes } else { minutes };
    (-720..=840).contains(&signed).then_some(signed)
}

fn text(elem: &Element, vr: Vr) -> Result<&str, &'static str> {
    if elem.vr != vr {
        return Err("incorrect temporal VR");
    }
    match &elem.value {
        Value::Str(s) => Ok(s),
        Value::Strings(v) if v.len() == 1 => Ok(&v[0]),
        Value::Bytes(v) if v.is_empty() => Ok(""),
        _ => Err("expected a single temporal value"),
    }
}

pub(crate) fn offset_value(elem: &Element) -> Result<Option<i16>, &'static str> {
    let s = text(elem, Vr::SH)?;
    if s.is_empty() {
        return Ok(None);
    }
    if s.len() > 16 {
        return Err("timezone offset exceeds SH length");
    }
    offset(s.trim_end_matches(' '))
        .map(Some)
        .ok_or("expected UTC offset from -1200 through +1400")
}

/// A complete Gregorian date (DA).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DicomDate {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

/// Local time (TM), preserving omitted components and fractional digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DicomTime<'a> {
    pub hour: u8,
    pub minute: Option<u8>,
    pub second: Option<u8>,
    pub fraction: Option<&'a str>,
}

impl DicomDate {
    fn encode(self, key: Tag) -> Result<String, DicosError> {
        let s = format!("{:04}{:02}{:02}", self.year, self.month, self.day);
        if Self::parse(&s) != Some(self) {
            return Err(invalid(key, "invalid DA"));
        }
        Ok(s)
    }

    /// Parse YYYYMMDD without accepting a partial date or a time suffix.
    pub fn parse(value: &str) -> Option<Self> {
        if value.len() != 8 {
            return None;
        }
        let date = DicomDateTime::parse(value)?;
        Some(Self {
            year: date.year,
            month: date.month?,
            day: date.day?,
        })
    }

    /// Combine DA and TM without assuming a timezone or adding precision.
    pub fn at(self, time: DicomTime<'_>) -> DicomDateTime<'_> {
        DicomDateTime {
            year: self.year,
            month: Some(self.month),
            day: Some(self.day),
            hour: Some(time.hour),
            minute: time.minute,
            second: time.second,
            fraction: time.fraction,
            offset_minutes: None,
        }
    }
}

/// A DT value with the precision supplied by the sender. No calendar or
/// clock components are inferred. Second 60 denotes a leap second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DicomDateTime<'a> {
    pub year: u16,
    pub month: Option<u8>,
    pub day: Option<u8>,
    pub hour: Option<u8>,
    pub minute: Option<u8>,
    pub second: Option<u8>,
    /// Fractional second digits, including leading and trailing zeros.
    pub fraction: Option<&'a str>,
    /// Only the explicit DT suffix, expressed as local time minus UTC.
    pub offset_minutes: Option<i16>,
}

impl<'a> DicomTime<'a> {
    fn encode(self, key: Tag) -> Result<String, DicosError> {
        encode_fields(
            String::new(),
            &[Some(self.hour), self.minute, self.second],
            self.fraction,
        )
        .filter(|s| DicomTime::parse(s) == Some(self))
        .ok_or_else(|| invalid(key, "invalid TM"))
    }

    /// Parse HH, HHMM or HHMMSS, optionally with fractional seconds.
    pub fn parse(value: &'a str) -> Option<Self> {
        if value.len() > 14 {
            return None;
        }
        Self::clock(value.trim_end_matches(' '))
    }

    // Padding is only legal at the end of the whole TM or DT, never
    // between a DT clock and its offset suffix.
    fn clock(s: &'a str) -> Option<Self> {
        let (digits, fraction) = match s.split_once('.') {
            Some((digits, f))
                if digits.len() == 6
                    && (1..=6).contains(&f.len())
                    && f.bytes().all(|c| c.is_ascii_digit()) =>
            {
                (digits, Some(f))
            }
            Some(_) => return None,
            None => (s, None),
        };
        if !matches!(digits.len(), 2 | 4 | 6) || !digits.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let time = Self {
            hour: digits[..2].parse().ok()?,
            minute: field(digits, 2),
            second: field(digits, 4),
            fraction,
        };
        (time.hour < 24
            && time.minute.is_none_or(|v| v < 60)
            && time.second.is_none_or(|v| v <= 60))
        .then_some(time)
    }
}

fn field(s: &str, i: usize) -> Option<u8> {
    s.get(i..i + 2)?.parse().ok()
}

fn offset_string(minutes: i16) -> Option<String> {
    if !(-720..=840).contains(&minutes) {
        return None;
    }
    let sign = if minutes < 0 { '-' } else { '+' };
    let n = minutes.unsigned_abs();
    Some(format!("{sign}{:02}{:02}", n / 60, n % 60))
}

impl<'a> DicomDateTime<'a> {
    pub(crate) fn encode(self, key: Tag) -> Result<String, DicosError> {
        let bad = || invalid(key, "invalid DT");
        let mut s = encode_fields(
            format!("{:04}", self.year),
            &[self.month, self.day, self.hour, self.minute, self.second],
            self.fraction,
        )
        .ok_or_else(bad)?;
        if let Some(minutes) = self.offset_minutes {
            s.push_str(&offset_string(minutes).ok_or_else(bad)?);
        }
        if DicomDateTime::parse(&s) != Some(self) {
            return Err(bad());
        }
        Ok(s)
    }

    /// Parse a single nonempty DICOM Date Time, preserving partial precision.
    pub fn parse(value: &'a str) -> Option<Self> {
        if value.len() > 26 || !value.is_ascii() {
            return None;
        }
        let s = value.trim_end_matches(' ');
        let (local, offset_minutes) = match s.find(['+', '-']) {
            Some(i) => (&s[..i], Some(offset(&s[i..])?)),
            None => (s, None),
        };
        let (date, time) = local.split_at(local.len().min(8));
        if !matches!(date.len(), 4 | 6 | 8) || !date.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let year = date[..4].parse().ok()?;
        let month = field(date, 4);
        let day = field(date, 6);
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let days = match month {
            Some(2) if leap => 29,
            Some(2) => 28,
            Some(4 | 6 | 9 | 11) => 30,
            Some(1..=12) | None => 31,
            _ => return None,
        };
        if day.is_some_and(|d| d == 0 || d > days) {
            return None;
        }
        let time = if time.is_empty() {
            None
        } else {
            Some(DicomTime::clock(time)?)
        };
        Some(Self {
            year,
            month,
            day,
            hour: time.map(|t| t.hour),
            minute: time.and_then(|t| t.minute),
            second: time.and_then(|t| t.second),
            fraction: time.and_then(|t| t.fraction),
            offset_minutes,
        })
    }

    // Relative frame timing uses complete timestamps. Work in integer
    // microseconds until after subtraction to preserve fractional endpoints.
    pub(crate) fn microseconds(&self, default_offset: Option<i16>) -> Option<i64> {
        let second = self.second?;
        if second == 60 || (self.offset_minutes.is_some() && default_offset.is_none()) {
            // No leap second table or known offset for the Content Time.
            return None;
        }
        let offset = self.offset_minutes.or(default_offset).unwrap_or(0);
        // Count Gregorian days from March 1, moving leap day to year end.
        let month = i64::from(self.month?);
        let year = i64::from(self.year) - i64::from(month <= 2);
        let march_month = (month + 9) % 12;
        let days = 365 * year + year.div_euclid(4) - year.div_euclid(100)
            + year.div_euclid(400)
            + (153 * march_month + 2) / 5
            + i64::from(self.day?)
            - 1;
        let minutes =
            (days * 24 + i64::from(self.hour?)) * 60 + i64::from(self.minute?) - i64::from(offset);
        let fraction = match self.fraction {
            None => 0,
            Some(s) => s.parse::<i64>().ok()? * 10_i64.pow(6 - s.len() as u32),
        };
        Some((minutes * 60 + i64::from(second)) * 1_000_000 + fraction)
    }

    /// Resolve the explicit suffix first, then the containing SOP instance's
    /// default. For nested items pass the top-level dataset.
    pub fn effective_offset_minutes(&self, instance: &Dataset) -> Result<Option<i16>, DicosError> {
        match self.offset_minutes {
            Some(minutes) => Ok(Some(minutes)),
            None => instance.timezone_offset_minutes(),
        }
    }
}

// Setters compare parsed fields to the input, so a gap in precision or
// a component wider than its field cannot silently shift later components.
fn encode_fields(
    mut value: String,
    fields: &[Option<u8>],
    fraction: Option<&str>,
) -> Option<String> {
    use std::fmt::Write;
    for part in fields.iter().flatten() {
        write!(value, "{part:02}").ok()?;
    }
    if let Some(f) = fraction {
        if f.len() > 6 {
            return None;
        }
        value.push('.');
        value.push_str(f);
    }
    Some(value)
}

impl Dataset {
    fn temporal_value(&self, key: Tag, vr: Vr) -> Result<Option<&str>, DicosError> {
        let Some(elem) = self.get(key) else {
            return Ok(None);
        };
        let s = text(elem, vr).map_err(|reason| invalid(key, reason))?;
        Ok((!s.is_empty()).then_some(s))
    }

    /// Read a single DA attribute. Missing and empty values return None.
    pub fn date(&self, key: Tag) -> Result<Option<DicomDate>, DicosError> {
        self.temporal_value(key, Vr::DA)?
            .map(|s| DicomDate::parse(s).ok_or_else(|| invalid(key, "invalid DA")))
            .transpose()
    }

    /// Read a single TM attribute. Missing and empty values return None.
    pub fn time(&self, key: Tag) -> Result<Option<DicomTime<'_>>, DicosError> {
        self.temporal_value(key, Vr::TM)?
            .map(|s| DicomTime::parse(s).ok_or_else(|| invalid(key, "invalid TM")))
            .transpose()
    }

    /// Read a single DT attribute. Missing and empty values return None.
    pub fn date_time(&self, key: Tag) -> Result<Option<DicomDateTime<'_>>, DicosError> {
        self.temporal_value(key, Vr::DT)?
            .map(|s| DicomDateTime::parse(s).ok_or_else(|| invalid(key, "invalid DT")))
            .transpose()
    }

    fn store_temporal(&mut self, key: Tag, vr: Vr, value: String) -> Result<(), DicosError> {
        if tag::dictionary(key).is_some_and(|(_, expected)| expected != vr) {
            return Err(invalid(key, "incorrect temporal VR"));
        }
        self.put_string(key, vr, value);
        Ok(())
    }

    /// Set one complete date after validating the calendar and registered VR.
    pub fn set_date(&mut self, key: Tag, date: DicomDate) -> Result<(), DicosError> {
        self.store_temporal(key, Vr::DA, date.encode(key)?)
    }

    /// Set a local time without adding seconds or rounding the fraction.
    pub fn set_time(&mut self, key: Tag, time: DicomTime<'_>) -> Result<(), DicosError> {
        self.store_temporal(key, Vr::TM, time.encode(key)?)
    }

    /// Set a DT with its original precision and optional explicit UTC offset.
    pub fn set_date_time(&mut self, key: Tag, dt: DicomDateTime<'_>) -> Result<(), DicosError> {
        self.store_temporal(key, Vr::DT, dt.encode(key)?)
    }

    /// Local time minus UTC in minutes, if specified by (0008,0201).
    pub fn timezone_offset_minutes(&self) -> Result<Option<i16>, DicosError> {
        let key = tag::TIMEZONE_OFFSET_FROM_UTC;
        let Some(elem) = self.get(key) else {
            return Ok(None);
        };
        offset_value(elem).map_err(|reason| invalid(key, reason))
    }

    /// Set the SOP instance's default offset without changing stored timestamps.
    pub fn set_timezone_offset_minutes(&mut self, minutes: i16) -> Result<(), DicosError> {
        let key = tag::TIMEZONE_OFFSET_FROM_UTC;
        let value = offset_string(minutes)
            .ok_or_else(|| invalid(key, "UTC offset outside -1200 through +1400"))?;
        self.put_string(key, Vr::SH, value);
        Ok(())
    }
}

/// One position in the equipment calibration history (PS3.3 C.7.5.1.1.1).
/// Dates may stand alone. A missing date denotes an empty position, which
/// cannot have a time. The separate DT calibration fields are independent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EquipmentCalibration<'a> {
    pub date: Option<DicomDate>,
    pub time: Option<DicomTime<'a>>,
}

const DATES: Tag = tag::DATE_OF_LAST_CALIBRATION;
const TIMES: Tag = tag::TIME_OF_LAST_CALIBRATION;

impl Dataset {
    /// Read the oldest-first equipment calibration history, retaining empty
    /// positions in populated attributes. Missing attributes yield an empty list.
    pub fn calibrations(&self) -> Result<Vec<EquipmentCalibration<'_>>, DicosError> {
        let mut entries = Vec::new();
        self.visit_calibrations(|entry| entries.push(entry))?;
        Ok(entries)
    }

    pub(crate) fn visit_calibrations<'a>(
        &'a self,
        mut visit: impl FnMut(EquipmentCalibration<'a>),
    ) -> Result<(), DicosError> {
        let mut times = crate::attributes::text_parts(self, TIMES, Vr::TM)?.peekable();
        let paired = times.peek().is_some();
        let mismatch = || invalid(TIMES, "expected one calibration time position per date");
        let mut previous = None;
        let mut latest = "";
        for day in crate::attributes::text_parts(self, DATES, Vr::DA)? {
            let clock = if paired {
                times.next().ok_or_else(mismatch)?
            } else {
                ""
            };
            let date = if day.is_empty() {
                None
            } else {
                Some(
                    DicomDate::parse(day)
                        .ok_or_else(|| invalid(DATES, "invalid calibration date"))?,
                )
            };
            let time = if clock.is_empty() {
                None
            } else {
                if date.is_none() {
                    return Err(invalid(TIMES, "calibration time without a date"));
                }
                Some(
                    DicomTime::parse(clock)
                        .ok_or_else(|| invalid(TIMES, "invalid calibration time"))?,
                )
            };
            if let Some(current) = date {
                if previous.is_some_and(|d| d > current) {
                    return Err(invalid(DATES, "calibration dates out of order"));
                }
                if previous != date {
                    latest = "";
                }
                // TM fields are fixed-width and ordered. A shorter prefix
                // overlaps the previous time and must not erase its precision.
                let clock = clock.trim_end_matches(' ');
                if clock < latest && !latest.starts_with(clock) {
                    return Err(invalid(TIMES, "calibration times out of order"));
                }
                latest = latest.max(clock);
                previous = date;
            }
            visit(EquipmentCalibration { date, time });
        }
        if times.next().is_some() {
            return Err(mismatch());
        }
        Ok(())
    }

    /// Replace both calibration attributes atomically. An empty slice removes
    /// both fields. Date-only histories omit Time of Last Calibration.
    pub fn set_calibrations(
        &mut self,
        entries: &[EquipmentCalibration<'_>],
    ) -> Result<(), DicosError> {
        let mut staged = Dataset::new();
        if entries.iter().any(|e| e.date.is_some()) {
            let dates = entries
                .iter()
                .map(|e| {
                    e.date
                        .map_or_else(|| Ok(String::new()), |d| d.encode(DATES))
                })
                .collect::<Result<Vec<_>, _>>()?;
            staged.insert(Element::new(DATES, Vr::DA, Value::Strings(dates)));
        }
        if entries.iter().any(|e| e.time.is_some()) {
            let times = entries
                .iter()
                .map(|e| {
                    e.time
                        .map_or_else(|| Ok(String::new()), |t| t.encode(TIMES))
                })
                .collect::<Result<Vec<_>, _>>()?;
            staged.insert(Element::new(TIMES, Vr::TM, Value::Strings(times)));
        }
        staged.visit_calibrations(|_| {})?;
        for key in [DATES, TIMES] {
            if let Some(elem) = staged.remove(key) {
                self.insert(elem);
            } else {
                self.remove(key);
            }
        }
        Ok(())
    }
}
