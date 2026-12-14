use super::{DisplayMode, Mode, Time, single_line};
use std::time::Duration;

#[test]
fn automatic_display_requires_an_interactive_destination_outside_ci() {
    assert_eq!(Mode::select(DisplayMode::Auto, true, false), Mode::Live);
    assert_eq!(Mode::select(DisplayMode::Auto, true, true), Mode::Plain);
    assert_eq!(Mode::select(DisplayMode::Auto, false, false), Mode::Plain);
    assert_eq!(Mode::select(DisplayMode::Plain, true, false), Mode::Plain);
    assert_eq!(Mode::select(DisplayMode::Progress, true, true), Mode::Live);
    assert_eq!(
        Mode::select(DisplayMode::Progress, false, false),
        Mode::Summary
    );
}

#[test]
fn elapsed_time_keeps_short_fractions_and_long_remainders() {
    assert_eq!(Time(Duration::from_millis(250)).to_string(), "0.25s");
    assert_eq!(Time(Duration::from_secs(83)).to_string(), "1m 23s");
    assert_eq!(Time(Duration::from_secs(3665)).to_string(), "1h 01m 05s");
}

#[test]
fn archive_names_cannot_start_a_new_line_or_control_the_cursor() {
    let text = single_line("目录\\file\n\x1b[2K");
    assert!(text.starts_with("目录\\file"));
    assert!(!text.contains(char::is_control));
}
