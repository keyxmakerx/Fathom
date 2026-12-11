// A vendor as people write it. The catalogue keys vendors by a lower-case token (`tplink`, `homeassistant`); a person
// reads "TP-Link" and "Home Assistant" (UI review polish: the Equipment list showed "HOMEASSISTANT", the quick card
// "ubiquiti USW-24-PoE"). A token not listed here is shown with its first letter raised.

const NAMES: Readonly<Record<string, string>> = {
  apc: 'APC',
  arista: 'Arista',
  cisco: 'Cisco',
  cyberpower: 'CyberPower',
  homeassistant: 'Home Assistant',
  icc: 'ICC',
  ikoolcore: 'iKOOLCORE',
  intel: 'Intel',
  juniper: 'Juniper',
  lenovo: 'Lenovo',
  mikrotik: 'MikroTik',
  netgate: 'Netgate',
  netgear: 'NETGEAR',
  panduit: 'Panduit',
  protectli: 'Protectli',
  qnap: 'QNAP',
  raspberrypi: 'Raspberry Pi',
  sipeed: 'Sipeed',
  synology: 'Synology',
  tplink: 'TP-Link',
  tripplite: 'Tripp Lite',
  ubiquiti: 'Ubiquiti',
};

export function vendorName(token: string): string {
  return NAMES[token.toLowerCase()] ?? token.replace(/^./, (c) => c.toUpperCase());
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
