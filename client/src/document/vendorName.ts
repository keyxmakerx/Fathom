// A vendor as people write it. The catalogue keys vendors by a lower-case token (`tplink`, `homeassistant`); a person
// reads "TP-Link" and "Home Assistant" (UI review polish: the Equipment list showed "HOMEASSISTANT", the quick card
// "ubiquiti USW-24-PoE"). The ids are the catalogue's keys and stay as they are; this is only how a panel or a list
// shows them.

const NAMES: Readonly<Record<string, string>> = {
  apc: 'APC',
  arista: 'Arista',
  cisco: 'Cisco',
  cyberpower: 'CyberPower',
  fortinet: 'Fortinet',
  homeassistant: 'Home Assistant',
  icc: 'ICC',
  ikoolcore: 'iKoolCore',
  intel: 'Intel',
  juniper: 'Juniper',
  lenovo: 'Lenovo',
  linux: 'Linux',
  mikrotik: 'MikroTik',
  netgate: 'Netgate',
  netgear: 'Netgear',
  opnsense: 'OPNsense',
  'palo-alto': 'Palo Alto',
  panduit: 'Panduit',
  protectli: 'Protectli',
  qnap: 'QNAP',
  raspberrypi: 'Raspberry Pi',
  sipeed: 'Sipeed',
  synology: 'Synology',
  tplink: 'TP-Link',
  'tp-link': 'TP-Link',
  tripplite: 'Tripp Lite',
  ubiquiti: 'Ubiquiti',
};

/** The vendor as written: a known id by its name, anything else with its first letter raised. Empty stays empty. */
export function vendorName(id: string): string {
  const key = id.trim().toLowerCase();
  if (key === '') return '';
  return NAMES[key] ?? id.trim().replace(/^./, (c) => c.toUpperCase());
}

/** A port kind as people say it, for the few catalogue tokens that are not already a word ("RJ45", "SFP+"). */
const KIND_WORDS: Readonly<Record<string, string>> = {
  nema_5_15r: 'NEMA 5-15 outlet',
  nema_5_15p: 'NEMA 5-15 plug',
  nema515r: 'NEMA 5-15 outlet',
  nema515p: 'NEMA 5-15 plug',
};

export function portKindWord(kind: string): string {
  return KIND_WORDS[kind] ?? (kind.includes('_') ? kind.replace(/_/g, ' ').toUpperCase() : kind);
}
