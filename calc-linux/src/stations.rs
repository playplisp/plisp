//! The stations' log names. Each station's files are named for a dim sum dish, a small hello to the
//! people on the line who open the log folder; screens, codes and docs keep S1, S2, S3. This table
//! is the one place the two meet, so tools find a station's files by its plain name.

/// Station, then the stem of its log files (`<stem>.log`, `.csv`, `.sig`).
pub const LOG_NAMES: [(&str, &str); 4] = [
    ("S1", "har_gow"),
    ("S2", "siu_mai"),
    ("S3", "cha_siu_bao"),
    ("parts", "dan_tat"),
];

/// The stem of a station's log files: `S3` → `cha_siu_bao`.
pub fn log_name(station: &str) -> Option<&'static str> {
    LOG_NAMES
        .iter()
        .find(|(s, _)| *s == station)
        .map(|(_, n)| *n)
}

/// The station a log file belongs to: `cha_siu_bao.log` → `S3`.
pub fn station_of(file: &str) -> Option<&'static str> {
    let stem = file.split('.').next()?;
    let stem = stem.split('-').next()?;
    LOG_NAMES.iter().find(|(_, n)| *n == stem).map(|(s, _)| *s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_station_has_its_dish_and_back() {
        assert_eq!(log_name("S3"), Some("cha_siu_bao"));
        assert_eq!(station_of("har_gow.log"), Some("S1"));
        assert_eq!(station_of("siu_mai-2026-11-29.csv"), Some("S2"));
        assert_eq!(station_of("dan_tat.sig"), Some("parts"));
        assert_eq!(station_of("s3.log"), None);
        for (s, n) in LOG_NAMES {
            assert_eq!(station_of(&format!("{n}.log")), Some(s));
        }
    }
}
