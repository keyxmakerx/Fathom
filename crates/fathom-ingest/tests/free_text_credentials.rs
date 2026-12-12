//! A password a person types into a pfSense or OPNsense `descr`, or into an XML comment, does not
//! reach the stored capture (CLAUDE.md rule 4). Found 2026-12-12 by a check over both platforms:
//! `WAN pppoe pw Pp4q` in a description, `wifi:Wq3zKEY`, and `<!-- old root pw Cm4z -->` were all
//! stored as written, because the gate's own detectors read shapes (crypt prefixes, hex, base64)
//! and secret words beside a value, and none of them reads a four-character password after `pw`.
//!
//! Four characters because people use them (CLAUDE.md rule 2): the checks found these at that
//! length, and pfSense's own user manager does not refuse a short password.

use std::path::{Path, PathBuf};

use fathom_ingest::dict::Dictionary;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate lives two levels under the repo root")
        .to_path_buf()
}

fn stored(platform: &str, comment: &str, descr: &str) -> String {
    let dict = Dictionary::load_platform(&repo_root(), platform).expect("dictionary loads");
    let xml = format!(
        "<?xml version=\"1.0\"?>\n<{platform}>\n{comment}\n<interfaces>\n<wan>\n<if>em0</if>\n\
         <descr><![CDATA[{descr}]]></descr>\n</wan>\n</interfaces>\n</{platform}>\n"
    );
    fathom_ingest::xml::ingest_xml(xml.as_bytes(), &dict)
        .expect("within the caps")
        .capture
        .text()
        .to_owned()
}

#[test]
fn a_typed_password_in_a_description_is_not_stored() {
    for platform in ["pfsense", "opnsense"] {
        for (descr, secret) in [
            ("WAN pppoe pw Pp4q", "Pp4q"),
            ("guest wifi pw Gw4k", "Gw4k"),
            ("wifi:Wq3zKEY", "Wq3zKEY"),
            ("wlan: Wq3zKEY", "Wq3zKEY"),
            ("psk Gw4k for the guest SSID", "Gw4k"),
            ("console pass: calvin", "calvin"),
            // The attack round's (2026-12-12): lower case, another separator, a login pair.
            ("WAN pppoe pw gw4k", "gw4k"),
            ("WAN pppoe pw hunter2", "hunter2"),
            ("guest wifi pw is Gw4k", "Gw4k"),
            ("guest wifi pw - Gw4k", "Gw4k"),
            ("iDRAC root/calvin", "calvin"),
            ("console admin/Cm4z", "Cm4z"),
        ] {
            let text = stored(platform, "", descr);
            assert!(!text.contains(secret), "{platform} {descr:?}:\n{text}");
            // The interface is still read.
            assert!(
                text.contains("<if>em0</if>"),
                "{platform} {descr:?}:\n{text}"
            );
        }
    }
}

#[test]
fn a_comment_beside_an_element_is_read_too() {
    let dict = Dictionary::load_platform(&repo_root(), "pfsense").expect("dictionary loads");
    for line in [
        "<if>em0</if> <!-- old root pw Cm4z -->",
        "<if>em0</if><!-- root password hunter2 -->",
    ] {
        let xml = format!(
            "<?xml version=\"1.0\"?>\n<pfsense>\n<interfaces>\n<wan>\n{line}\n\
             <descr>WAN</descr>\n</wan>\n</interfaces>\n</pfsense>\n"
        );
        let out = fathom_ingest::xml::ingest_xml(xml.as_bytes(), &dict).expect("within the caps");
        let text = out.capture.text();
        assert!(
            !text.contains("Cm4z") && !text.contains("hunter2"),
            "{line}:\n{text}"
        );
        // The element beside it is still read.
        assert!(text.contains("<if>em0</if>"), "{line}:\n{text}");
    }
}

#[test]
fn a_typed_password_in_an_xml_comment_is_not_stored() {
    for platform in ["pfsense", "opnsense"] {
        for (comment, secret) in [
            ("<!-- old root pw Cm4z -->", "Cm4z"),
            ("<!-- cpwd Ab12cd35 -->", "Ab12cd35"),
            ("<!-- admin/Winter2026! -->", "Winter2026!"),
            ("<!-- admin/Cm4z -->", "Cm4z"),
            ("<!-- WAN pppoe pw Pp4q-->", "Pp4q"),
            ("<!-- old root pw is Cm4z -->", "Cm4z"),
        ] {
            let text = stored(platform, comment, "WAN");
            assert!(!text.contains(secret), "{platform} {comment:?}:\n{text}");
        }
    }
}

/// (`uplink to the key switch` is not among them: the gate's own sweep already destroyed a
/// description with `key` in it before this change, and still does.)
#[test]
fn descriptions_and_comments_with_no_password_are_kept() {
    for platform in ["pfsense", "opnsense"] {
        for descr in [
            "WAN",
            "LAN & servers",
            "IoT VLAN",
            "Guest wifi",
            "wifi: Office5G",
            "PW Vlan100 to PE2",
            "patch PP4 to Rack4b",
        ] {
            let text = stored(platform, "", descr);
            assert!(text.contains(descr), "{platform} {descr:?}:\n{text}");
        }
        let comment = "<!-- moved the WAN to igb1 on 2026-11-02 -->";
        let text = stored(platform, comment, "WAN");
        assert!(text.contains(comment), "{platform}:\n{text}");
    }
}
