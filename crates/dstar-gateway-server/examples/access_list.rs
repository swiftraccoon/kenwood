//! A `DExtra` reflector with a file that says who may link and who may talk.
//!
//! A line `ban CALLSIGN` refuses the links of a station, and `listen CALLSIGN`
//! lets it only listen. Of two lines for a station the later one counts. All
//! other stations may talk. Empty lines and lines that begin with `#` are
//! ignored. The file is read once, before the start.
//!
//! ```text
//! cargo run -p dstar-gateway-server --example access_list -- 127.0.0.1:30001 access.txt
//! ```

use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::fs;
use std::str::FromStr;

use dstar_gateway_core::{Callsign, Module, ProtocolKind, RejectReason, TypeError};
use dstar_gateway_server::{
    AccessPolicy, ClientAuthorizer, LinkAttempt, Reflector, ReflectorConfig,
};

// Dependencies that this example does not use.
use checked_newtype as _;
use tracing as _;
use trybuild as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    Ban,
    Listen,
}

/// The stations that may not talk.
#[derive(Debug)]
struct AccessList(HashMap<Callsign, Rule>);

#[derive(Debug, thiserror::Error)]
enum AccessListError {
    #[error("line {line} is neither `ban CALLSIGN` nor `listen CALLSIGN`")]
    Rule { line: usize },
    #[error("line {line}: {source}")]
    Callsign { line: usize, source: TypeError },
}

impl FromStr for AccessList {
    type Err = AccessListError;

    fn from_str(text: &str) -> Result<Self, AccessListError> {
        let mut rules = HashMap::new();
        for (text, line) in text.lines().zip(1..) {
            let words: Vec<&str> = text.split_whitespace().collect();
            let (rule, callsign) = match words.as_slice() {
                [] => continue,
                [word, ..] if word.starts_with('#') => continue,
                ["ban", callsign] => (Rule::Ban, callsign),
                ["listen", callsign] => (Rule::Listen, callsign),
                _ => return Err(AccessListError::Rule { line }),
            };
            let callsign = callsign
                .parse()
                .map_err(|source| AccessListError::Callsign { line, source })?;
            let _replaced = rules.insert(callsign, rule);
        }
        Ok(Self(rules))
    }
}

impl ClientAuthorizer for AccessList {
    fn authorize(&self, request: &LinkAttempt) -> Result<AccessPolicy, RejectReason> {
        match self.0.get(&request.callsign) {
            Some(Rule::Ban) => Err(RejectReason::Banned {
                reason: "the access list bans this station".to_owned(),
            }),
            Some(Rule::Listen) => Ok(AccessPolicy::ReadOnly),
            None => Ok(AccessPolicy::ReadWrite),
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt::init();
    let arguments: Vec<String> = env::args().skip(1).collect();
    let [address, file] = arguments.as_slice() else {
        return Err("arguments: ADDRESS:PORT FILE".into());
    };
    let access: AccessList = fs::read_to_string(file)?
        .parse()
        .map_err(|error: AccessListError| format!("{file}: {error}"))?;
    let config = ReflectorConfig::builder()
        .callsign("XRF000".parse()?)
        .modules([Module::A, Module::B, Module::C])
        .bind(address.parse()?)
        .disable(ProtocolKind::DPlus)
        .disable(ProtocolKind::Dcs)
        .build()?;
    Reflector::new(config, access).run().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_is_a_rule_for_one_station() -> Result<(), Box<dyn Error>> {
        let AccessList(rules) = "# test\n\nlisten W1AW\n listen\tN0CALL\nban W1AW\n".parse()?;
        let expected = [("W1AW", Rule::Ban), ("N0CALL", Rule::Listen)];
        assert_eq!(rules.len(), expected.len(), "{rules:?}");
        for (callsign, rule) in expected {
            let found = rules.get(&callsign.parse()?);
            assert_eq!(found, Some(&rule), "{callsign}");
        }
        Ok(())
    }

    #[test]
    fn a_station_without_a_rule_may_talk() -> Result<(), Box<dyn Error>> {
        let access: AccessList = "ban W1AW\nlisten N0CALL\n".parse()?;
        let decide = |callsign: &str| -> Result<_, Box<dyn Error>> {
            Ok(access.authorize(&LinkAttempt {
                protocol: ProtocolKind::DExtra,
                callsign: callsign.parse()?,
                peer: "192.0.2.1:30001".parse()?,
                module: Module::A,
            }))
        };
        let banned = decide("W1AW")?;
        assert!(
            matches!(banned, Err(RejectReason::Banned { .. })),
            "{banned:?}"
        );
        assert_eq!(decide("N0CALL")?, Ok(AccessPolicy::ReadOnly), "a listener");
        assert_eq!(decide("N1CALL")?, Ok(AccessPolicy::ReadWrite), "others");
        Ok(())
    }

    #[test]
    fn a_line_that_is_no_rule_refuses_the_file() {
        for line in ["allow N0CALL", "ban", "ban W1AW N0CALL", "BAN W1AW"] {
            let result: Result<AccessList, _> = format!("ban W1AW\n{line}\n").parse();
            assert!(
                matches!(result, Err(AccessListError::Rule { line: 2 })),
                "{line}: {result:?}"
            );
        }
        let result: Result<AccessList, _> = "ban W1AW\n\nban CALLSIGN-TOO-LONG\n".parse();
        assert!(
            matches!(result, Err(AccessListError::Callsign { line: 3, .. })),
            "{result:?}"
        );
    }
}
