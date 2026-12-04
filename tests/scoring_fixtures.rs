//! Golden vectors shared with the browser (`fixtures/scoring.json`).

use bones::protocol::GameMode;
use bones::scoring::{can_keep_die, score_dice, score_held};
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Debug, Deserialize)]
struct FixtureFile {
    version: u32,
    cases: Vec<FixtureCase>,
}

#[derive(Debug, Deserialize)]
struct FixtureCase {
    id: String,
    op: String,
    mode: String,
    dice: Vec<u8>,
    #[serde(default)]
    selected: Vec<usize>,
    #[serde(default)]
    index: Option<usize>,
    want: Option<FixtureWant>,
    #[serde(default)]
    keep: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct FixtureWant {
    points: u32,
    auto_win: bool,
    #[serde(default)]
    used: Vec<usize>,
}

fn parse_mode(mode: &str) -> GameMode {
    match mode {
        "farkle" => GameMode::Farkle,
        _ => GameMode::Bones,
    }
}

fn load() -> FixtureFile {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/scoring.json");
    let raw =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

#[test]
fn scoring_fixtures_match_rust() {
    let file = load();
    assert_eq!(file.version, 1, "unexpected fixtures version");
    for case in file.cases {
        let mode = parse_mode(&case.mode);
        match case.op.as_str() {
            "score_dice" => {
                let got = score_dice(mode, &case.dice);
                match case.want {
                    None => assert!(got.is_none(), "{}: expected no score", case.id),
                    Some(want) => {
                        let got = got.unwrap_or_else(|| panic!("{}: expected score", case.id));
                        assert_eq!(got.points, want.points, "{}", case.id);
                        assert_eq!(got.auto_win, want.auto_win, "{}", case.id);
                    }
                }
            }
            "score_held" => {
                let got = score_held(mode, &case.dice, &case.selected);
                match case.want {
                    None => assert!(got.is_none(), "{}: expected no held score", case.id),
                    Some(want) => {
                        let got = got.unwrap_or_else(|| panic!("{}: expected held score", case.id));
                        assert_eq!(got.points, want.points, "{}", case.id);
                        assert_eq!(got.auto_win, want.auto_win, "{}", case.id);
                        if !want.used.is_empty() {
                            assert_eq!(got.used, want.used, "{} used indices", case.id);
                        }
                    }
                }
            }
            "can_keep_die" => {
                let index = case.index.expect("can_keep_die needs index");
                let want = case.keep.expect("can_keep_die needs keep");
                assert_eq!(can_keep_die(mode, &case.dice, index), want, "{}", case.id);
            }
            other => panic!("unknown op {other} in {}", case.id),
        }
    }
}
