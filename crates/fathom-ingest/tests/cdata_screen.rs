//! A kept text field is screened for a credential in the text it MEANS, not in
//! the bytes it was written in (CLAUDE.md rule 4).
//!
//! pfSense writes every `<descr>` inside `<![CDATA[ ... ]]>`: `xmlparse.inc`
//! (`dump_xml_config_raw`, the `htmlspecialchars` + `<![CDATA[` branch and the
//! decoding on read), read 2026-12-12. The unshaped sweep used to read the raw
//! span, which starts at `<![CDATA[`, so the word before the colon was
//! `<![CDATA[psk` and no secret word. Every real pfSense backup hit this.
//!
//! Each case here puts a credential, at the length a person types, in a field
//! the dictionary keeps, wrapped in the ways the format allows, and asserts no
//! byte of it is in `{:?}` of the output (capture, ledger, residue, drops and
//! fragment).

use std::path::{Path, PathBuf};

use fathom_ingest::dict::Dictionary;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate lives two levels under the repo root")
        .to_path_buf()
}

fn run(platform: &str, paste: &str) -> fathom_ingest::IngestOutput {
    let dict = Dictionary::load_platform(&repo_root(), platform).expect("dictionary loads");
    fathom_ingest::xml::ingest_xml(paste.as_bytes(), &dict).expect("within the caps")
}

fn assert_gone(platform: &str, paste: &str, secret: &str) {
    let out = run(platform, paste);
    let dump = format!("{out:?}");
    assert!(
        !dump.contains(secret),
        "{secret} survived on {platform}:\n{paste}\n{}",
        out.capture.text()
    );
}

/// A pfSense document with the three kept descr fields filled by the caller.
fn pfsense(lan: &str, vlan: &str, rule: &str) -> String {
    format!(
        r#"<?xml version="1.0"?>
<pfsense>
	<version>23.3</version>
	<system>
		<hostname>fw1</hostname>
		<domain>home.arpa</domain>
	</system>
	<interfaces>
		<lan>
			<if>igb1</if>
			<enable></enable>
			<descr>{lan}</descr>
			<ipaddr>192.168.1.1</ipaddr>
			<subnet>24</subnet>
		</lan>
	</interfaces>
	<vlans>
		<vlan>
			<if>igb1</if>
			<tag>10</tag>
			<descr>{vlan}</descr>
			<vlanif>igb1.10</vlanif>
		</vlan>
	</vlans>
	<filter>
		<rule>
			<type>pass</type>
			<interface>lan</interface>
			<descr>{rule}</descr>
		</rule>
	</filter>
</pfsense>
"#
    )
}

/// An OPNsense document: interface and VLAN descr, a legacy rule's descr and
/// an MVC rule's description.
fn opnsense(lan: &str, vlan: &str, legacy: &str, mvc: &str) -> String {
    format!(
        r#"<?xml version="1.0"?>
<opnsense>
  <theme>opnsense</theme>
  <system>
    <hostname>painite</hostname>
    <domain>home.arpa</domain>
  </system>
  <interfaces>
    <lan>
      <enable>1</enable>
      <if>igb1</if>
      <descr>{lan}</descr>
      <ipaddr>192.168.1.1</ipaddr>
      <subnet>24</subnet>
    </lan>
  </interfaces>
  <vlans version="1.0.0">
    <vlan uuid="4c0f5d2e-8a7b-4c3d-9e1f-2a3b4c5d6e7f">
      <if>igb1</if>
      <tag>10</tag>
      <descr>{vlan}</descr>
      <vlanif>vlan0.10</vlanif>
    </vlan>
  </vlans>
  <filter>
    <rule uuid="9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d">
      <type>pass</type>
      <interface>lan</interface>
      <descr>{legacy}</descr>
    </rule>
  </filter>
  <OPNsense>
    <Firewall>
      <Filter version="1.0.4">
        <rules>
          <rule uuid="0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d">
            <enabled>1</enabled>
            <action>pass</action>
            <description>{mvc}</description>
          </rule>
        </rules>
      </Filter>
    </Firewall>
  </OPNsense>
</opnsense>
"#
    )
}

const BOTH: [&str; 2] = ["pfsense", "opnsense"];

/// The document for `platform` with `text` in every kept descr at once, so one
/// secret is looked for in every field.
fn everywhere(platform: &str, text: &str) -> String {
    if platform == "pfsense" {
        pfsense(text, text, text)
    } else {
        opnsense(text, text, text, text)
    }
}

/// The documented repro: the credential word is the first word of a CDATA.
#[test]
fn a_cdata_psk_is_destroyed_wherever_a_descr_is_kept() {
    for platform in BOTH {
        let doc = everywhere(platform, "<![CDATA[psk: Hunter22]]>");
        assert_gone(platform, &doc, "Hunter22");
    }
}

#[test]
fn a_cdata_password_on_an_interface_is_destroyed() {
    assert_gone(
        "pfsense",
        &pfsense(
            "<![CDATA[password: Zx4Rt9Lm]]>",
            "<![CDATA[Users]]>",
            "<![CDATA[Allow]]>",
        ),
        "Zx4Rt9Lm",
    );
    assert_gone(
        "opnsense",
        &opnsense("<![CDATA[password: Zx4Rt9Lm]]>", "Users", "Allow", "Allow"),
        "Zx4Rt9Lm",
    );
}

#[test]
fn a_cdata_value_on_a_vlan_is_destroyed() {
    assert_gone(
        "pfsense",
        &pfsense("LAN", "<![CDATA[secret=Vl4nK3y9]]>", "Allow"),
        "Vl4nK3y9",
    );
    assert_gone(
        "opnsense",
        &opnsense("LAN", "<![CDATA[secret=Vl4nK3y9]]>", "Allow", "Allow"),
        "Vl4nK3y9",
    );
}

#[test]
fn a_cdata_value_on_a_legacy_rule_is_destroyed() {
    assert_gone(
        "pfsense",
        &pfsense("LAN", "Users", "<![CDATA[psk: Rl7Qw3Zp]]>"),
        "Rl7Qw3Zp",
    );
    assert_gone(
        "opnsense",
        &opnsense("LAN", "Users", "<![CDATA[psk: Rl7Qw3Zp]]>", "Allow"),
        "Rl7Qw3Zp",
    );
}

#[test]
fn a_cdata_mvc_rule_description_is_destroyed() {
    assert_gone(
        "opnsense",
        &opnsense("LAN", "Users", "Allow", "<![CDATA[token: Mv9Hd2Kc]]>"),
        "Mv9Hd2Kc",
    );
}

/// `<![CDATA[pass]]><![CDATA[word: x9Kq2]]>` is `password: x9Kq2` once read.
#[test]
fn a_cdata_split_in_two_is_read_as_one_text() {
    for platform in BOTH {
        let doc = everywhere(platform, "<![CDATA[pass]]><![CDATA[word: x9Kq2]]>");
        assert_gone(platform, &doc, "x9Kq2");
    }
}

#[test]
fn text_mixed_with_cdata_is_read_as_one_text() {
    for platform in BOTH {
        let doc = everywhere(platform, "Guest <![CDATA[psk: Mx5Tn8Vb]]>");
        assert_gone(platform, &doc, "Mx5Tn8Vb");
        let doc = everywhere(platform, "pass<![CDATA[word: Ab3Cd6Ef]]>");
        assert_gone(platform, &doc, "Ab3Cd6Ef");
        let doc = everywhere(platform, "ps<![CDATA[k]]>: Gh2Jk5Lm");
        assert_gone(platform, &doc, "Gh2Jk5Lm");
    }
}

/// The same hole without CDATA: an entity hides the colon from the raw bytes.
#[test]
fn an_entity_encoded_separator_is_read_as_the_character() {
    for platform in BOTH {
        let doc = everywhere(platform, "psk&#58; Hunter22");
        assert_gone(platform, &doc, "Hunter22");
        let doc = everywhere(platform, "<![CDATA[psk&#x3d;Hunter22]]>");
        assert_gone(platform, &doc, "Hunter22");
    }
}

/// A comment in the middle of the text is not part of the text.
#[test]
fn a_comment_inside_the_text_does_not_hide_the_key() {
    for platform in BOTH {
        let doc = everywhere(platform, "psk<!-- note -->: Hunter22");
        assert_gone(platform, &doc, "Hunter22");
    }
}

/// An attribute is read decoded too.
#[test]
fn an_entity_encoded_attribute_value_is_read_as_the_character() {
    let doc = pfsense("LAN", "Users", "Allow").replace("<lan>", "<lan note=\"psk&#58; Hunter22\">");
    assert_gone("pfsense", &doc, "Hunter22");
}

/// A document that does not parse is swept line by line; a CDATA in it reads
/// the same way.
#[test]
fn a_cdata_in_a_document_that_does_not_parse_is_destroyed() {
    for platform in BOTH {
        let doc = "<pfsense>\n<interfaces><lan><descr><![CDATA[psk: Hunter22]]></descr>\n";
        assert_gone(platform, doc, "Hunter22");
    }
}

/// What the sweep must not take: an ordinary CDATA descr stays readable.
#[test]
fn an_ordinary_cdata_descr_is_kept() {
    let out = run(
        "pfsense",
        &pfsense("<![CDATA[LAN &amp; servers]]>", "IoT VLAN", "Allow"),
    );
    assert!(out.capture.text().contains("LAN &amp; servers"));
}
