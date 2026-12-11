// UI review r1 (polish, handed over to package 3): a catalogue's vendor id ("ubiquiti", "tplink") as people write the
// name. The ids are the catalogue's keys and stay as they are; this is only how a panel or a list shows them.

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
