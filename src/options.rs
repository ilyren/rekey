//! What the command line asks for.

use crate::keys::{ControlKeys, Key, key_name, parse_key};
use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Debug, Default, PartialEq)]
pub struct Options {
    pub play: bool,
    pub path: Option<PathBuf>,
    pub keys: ControlKeys,
}

pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--play") => options.play = true,
            Some("--record-key") => options.keys.record = function_key("--record-key", args.next())?,
            Some("--stop-key") => options.keys.stop = function_key("--stop-key", args.next())?,
            Some(option) if option.starts_with("--") => {
                return Err(format!("unknown option '{option}'. There are --play, --record-key f7 and --stop-key f8"));
            }
            _ if options.path.is_some() => {
                return Err(format!("can't open more than one script, such as {}", arg.display()));
            }
            _ => options.path = Some(arg.into()),
        }
    }
    if options.keys.record == options.keys.stop {
        let name = key_name(options.keys.stop);
        return Err(format!(
            "{name} can't both record and stop scripts. Choose two different keys: --record-key f7 --stop-key f8"
        ));
    }
    Ok(options)
}

/// Other programs don't get these keys while rekey is open, so ones that type are not allowed.
fn function_key(option: &str, name: Option<OsString>) -> Result<Key, String> {
    let key = name.and_then(|name| parse_key(name.to_str()?).ok());
    // Windows keeps F12 for debuggers.
    key.filter(|key| matches!(key, 0x70..=0x87) && *key != 0x7B)
        .ok_or_else(|| format!("{option} needs a function key from f1 to f24, but not f12: {option} f8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_all(args: &[&str]) -> Result<Options, String> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn options_come_in_any_order() {
        let keys = ControlKeys { record: 0x76, stop: 0x77 };
        let expected = Options { play: true, path: Some("a.rekey".into()), keys };
        assert_eq!(parse_all(&["--record-key", "f7", "a.rekey", "--stop-key", "F8", "--play"]), Ok(expected));
        assert_eq!(parse_all(&[]), Ok(Options::default()));
    }

    #[test]
    fn what_makes_no_sense_is_refused() {
        for (args, error) in [
            (["--stop-key=f8", "a.rekey"], "unknown option '--stop-key=f8'"),
            (["a.rekey", "--help"], "unknown option '--help'"),
            (["a.rekey", "b.rekey"], "can't open more than one script, such as b.rekey"),
        ] {
            assert!(parse_all(&args).unwrap_err().starts_with(error), "{args:?}");
        }
    }

    #[test]
    fn keys_can_be_swapped() {
        let keys = ControlKeys { record: 0x79, stop: 0x78 };
        assert_eq!(parse_all(&["--record-key", "f10", "--stop-key", "f9"]).unwrap().keys, keys);
    }

    #[test]
    fn bad_keys_are_refused() {
        for args in [&["--stop-key", "q"][..], &["--stop-key", "f12"], &["--stop-key", "f25"], &["--stop-key"]] {
            let error = "--stop-key needs a function key from f1 to f24, but not f12: --stop-key f8";
            assert_eq!(parse_all(args), Err(error.into()), "{args:?}");
        }
        // F10 stops scripts unless something else is chosen.
        for args in [&["--record-key", "f10"][..], &["--record-key", "f7", "--stop-key", "f7"]] {
            assert!(parse_all(args).unwrap_err().ends_with("Choose two different keys: --record-key f7 --stop-key f8"));
        }
    }
}
