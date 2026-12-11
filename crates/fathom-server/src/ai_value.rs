//! What an AI app may write for a field besides the spelling read_design shows.
//!
//! An app writes what a person would: `tcp` or `TCP` for a published port's protocol,
//! `EOS 4.18.11M` for a version. The design keeps the protocol as its number and the version
//! alone, since the device's platform already names the OS and `fathom_rules::version`
//! compares bare versions. So those spellings are read into the stored one before the value
//! is checked; nothing else is guessed. A value that still does not fit is refused with what
//! the field takes ([`takes`]), never with the value itself.

use core::any::TypeId;

use fathom_canon::Json;
use fathom_ir::bag::FieldKey;
use fathom_ir::generated::accessors::slot_type;
use fathom_ir::scalar;

/// The names `docker run -p`'s `/proto` suffix takes, and the numbers `PublishedPort.protocol`
/// stores for them (schema.yaml cites both).
const PROTOCOLS: [(&str, u8); 3] = [("tcp", 6), ("udp", 17), ("sctp", 132)];

/// `value` as the field's stored spelling, where it is one of the forms above.
pub fn normalise(key: FieldKey, value: &Json) -> Json {
    let Some((tid, _)) = slot_type(key) else {
        return value.clone();
    };
    if tid == TypeId::of::<scalar::IpProtocol>() {
        return match value {
            Json::Int(n) => Json::Str(n.to_string()),
            Json::Str(s) => {
                let s = s.trim();
                let number = PROTOCOLS
                    .iter()
                    .find(|(name, _)| s.eq_ignore_ascii_case(name))
                    .map(|(_, n)| n.to_string());
                Json::Str(number.unwrap_or_else(|| s.to_owned()))
            }
            other => other.clone(),
        };
    }
    if tid == TypeId::of::<scalar::OsVersion>() {
        if let Json::Str(s) = value {
            return Json::Str(bare_version(s).unwrap_or(s).to_owned());
        }
    }
    // MOD-5 (sign-off r-model-gaps, 2026-12-09): a port is stored as text, "8080", as every
    // scalar is, but an app writes the number, 8080, or copies `docker ps`, "80/tcp". Both were
    // refused with no word on what the field takes, which an app reported as "published ports
    // refuse tcp". The protocol is its own field, so a /tcp, /udp or /sctp after a port is
    // left out only when it names one of those three.
    if tid == TypeId::of::<scalar::L4Port>() {
        return match value {
            Json::Int(n) => Json::Str(n.to_string()),
            Json::Str(s) => {
                let s = s.trim();
                let bare = s
                    .rsplit_once('/')
                    .filter(|(_, proto)| {
                        PROTOCOLS.iter().any(|(p, _)| proto.eq_ignore_ascii_case(p))
                    })
                    .map_or(s, |(port, _)| port.trim());
                Json::Str(bare.to_owned())
            }
            other => other.clone(),
        };
    }
    // The other whole-number scalars: a JSON number is read as the text it stands for.
    let numbers = [
        TypeId::of::<scalar::VlanId>(),
        TypeId::of::<scalar::Asn>(),
        TypeId::of::<scalar::Seconds>(),
        TypeId::of::<scalar::Kilobytes>(),
    ];
    if numbers.contains(&tid) {
        if let Json::Int(n) = value {
            return Json::Str(n.to_string());
        }
    }
    value.clone()
}

/// `EOS 4.18.11M` -> `4.18.11M`: when exactly one word has a digit in it, that word is the
/// version and the others name the OS or the release (`Ubuntu 26.04 LTS`). Two such words
/// (`Windows Server 2022 21H2`) are not guessed between.
fn bare_version(s: &str) -> Option<&str> {
    let mut numbered = s
        .split_whitespace()
        .filter(|w| w.bytes().any(|b| b.is_ascii_digit()));
    let version = numbered.next()?;
    numbered.next().is_none().then_some(version)
}

/// What the field takes, for a refusal; `None` where read_design's shape says it already.
pub fn takes(key: FieldKey) -> Option<&'static str> {
    let (tid, _) = slot_type(key)?;
    if tid == TypeId::of::<scalar::IpProtocol>() {
        return Some("tcp, udp or sctp in any case, or the protocol's number from 0 to 255");
    }
    if tid == TypeId::of::<scalar::L4Port>() {
        return Some(
            "a port number from 0 to 65535, as a number or text; a /tcp, /udp or /sctp after it \
             is left out, since the protocol is its own field",
        );
    }
    if tid == TypeId::of::<scalar::VlanId>() {
        return Some("a VLAN ID from 1 to 4094, as a number or text");
    }
    if tid == TypeId::of::<scalar::OsVersion>() {
        return Some(
            "a version such as 4.18.11M or 26.04, with an OS name before it if you like \
             (\"EOS 4.18.11M\"); the platform names the OS, so only the version is kept",
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use fathom_ir::generated::ir_types::{DeviceField, PublishedPortField};

    fn s(v: &str) -> Json {
        Json::Str(v.into())
    }

    #[test]
    fn a_protocol_is_read_by_name_in_any_case_or_by_number() {
        let key = PublishedPortField::Protocol.key();
        for (sent, kept) in [
            ("tcp", "6"),
            ("TCP", "6"),
            ("Udp", "17"),
            ("SCTP", "132"),
            ("6", "6"),
        ] {
            assert_eq!(normalise(key, &s(sent)), s(kept), "{sent}");
        }
        assert_eq!(normalise(key, &Json::Int(17)), s("17"));
        assert_eq!(normalise(key, &s("icmpish")), s("icmpish"), "not guessed");
    }

    /// MOD-5: what an app copies from `docker ps` or writes as a number reaches the stored
    /// spelling, and the whole published port then checks as a real value.
    #[test]
    fn a_port_is_read_as_a_number_or_with_its_protocol_after_it() {
        use fathom_ir::generated::accessors::slot_from_canon;
        let key = PublishedPortField::ContainerPort.key();
        for (sent, kept) in [
            (Json::Int(80), "80"),
            (s("80"), "80"),
            (s("80/tcp"), "80"),
            (s(" 8443/TCP "), "8443"),
            (s("53/udp"), "53"),
        ] {
            let got = normalise(key, &sent);
            assert_eq!(got, s(kept), "{sent:?}");
            assert!(slot_from_canon(key, &got).is_ok(), "{sent:?}");
        }
        assert_eq!(normalise(key, &s("80/http")), s("80/http"), "not guessed");
        assert!(slot_from_canon(key, &normalise(key, &s("80/http"))).is_err());
        assert!(takes(key).unwrap().contains("65535"));
        let protocol = PublishedPortField::Protocol.key();
        assert!(slot_from_canon(protocol, &normalise(protocol, &s("tcp"))).is_ok());
    }

    #[test]
    fn a_vlan_id_is_read_as_a_number() {
        use fathom_ir::generated::ir_types::VlanField;
        let key = VlanField::VlanId.key();
        assert_eq!(normalise(key, &Json::Int(50)), s("50"));
        assert!(takes(key).unwrap().contains("4094"));
    }

    #[test]
    fn a_version_keeps_the_one_word_with_a_digit() {
        let key = DeviceField::OsVersion.key();
        for (sent, kept) in [
            ("EOS 4.18.11M", "4.18.11M"),
            ("Ubuntu 26.04", "26.04"),
            ("Ubuntu 26.04 LTS", "26.04"),
            ("Junos OS 21.4R3-S1", "21.4R3-S1"),
            ("4.18.11M", "4.18.11M"),
        ] {
            assert_eq!(normalise(key, &s(sent)), s(kept), "{sent}");
        }
        let two = "Windows Server 2022 21H2";
        assert_eq!(normalise(key, &s(two)), s(two), "not guessed");
    }

    #[test]
    fn other_fields_are_left_as_sent() {
        let key = DeviceField::Hostname.key();
        assert_eq!(normalise(key, &s("TCP core 1")), s("TCP core 1"));
        assert_eq!(takes(key), None);
    }
}
