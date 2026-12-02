//! Station rows captured from the version-1 Registry before check-ins were typed.
use crate::directorates::registry::store::StationRecordFile;
use crate::wire::CheckIn;

const FULL: &str = include_str!("fixtures/station-full.json");
const EXTRA: &str = include_str!("fixtures/station-extra.json");
const MALFORMED: &str = include_str!("fixtures/station-malformed.json");

#[test]
fn a_station_check_in_is_read_and_written_as_before() {
    for (text, capacity, has_extra) in [(FULL, 2, false), (EXTRA, 2, true), (MALFORMED, 0, false)] {
        let file: StationRecordFile = serde_json::from_str(text).unwrap();
        let record = file.into_station_record().unwrap();
        let check_in = CheckIn::read(record.info());
        assert_eq!(check_in.common.capacity, capacity);
        assert_eq!(check_in.common.roles, ["execution"]);
        assert_eq!(check_in.common.operations, ["G"]);
        assert_eq!(record.info().contains_key("future_peer"), has_extra);
        assert_eq!(
            serde_json::to_string_pretty(&record).unwrap(),
            text.trim_end()
        );
    }
}
