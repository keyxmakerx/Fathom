import { describe, expect, it } from 'vitest';

import type { PlanFields, PlanKind, PlanRecord } from '../api/ipPlan';
import { netboxFiles } from '../components/organisation/ipPlanModel';
import { gateTable } from './gate';
import { applyPlanImport, importCounts, kindOf, planImport } from './ipPlanImport';
import { readImport } from './read';

let n = 0;
const rec = (kind: PlanKind, fields: PlanFields): PlanRecord => ({ id: `01K${String((n += 1)).padStart(23, '0')}`, kind, version: 1, fields, lapsed: false, addresses: null, usable: null });
const passed = (csv: string) => gateTable(readImport(csv), async (t) => t);

describe('NetBox files into the IP plan (ADR-0083 decision 6)', () => {
  it('knows each NetBox list by its columns, as Download for NetBox writes them and as a NetBox table export heads them', () => {
    expect(kindOf(['prefix', 'rir', 'description'])).toBe('aggregate');
    expect(kindOf(['prefix', 'vrf', 'vlan', 'status', 'role', 'is_pool', 'mark_utilized', 'description'])).toBe('prefix');
    expect(kindOf(['Prefix', 'Status', 'VRF', 'Is Pool'])).toBe('prefix');
    expect(kindOf(['Start address', 'End address', 'VRF', 'Status'])).toBe('range');
    expect(kindOf(['address', 'vrf', 'status', 'role', 'dns_name', 'description'])).toBe('address');
    expect(kindOf(['name', 'rd', 'enforce_unique', 'import_targets', 'export_targets', 'description'])).toBe('vrf');
    expect(kindOf(['name', 'slug', 'vid_ranges', 'description'])).toBe('vlan_group');
    expect(kindOf(['group', 'vid', 'name', 'status', 'description'])).toBe('vlan');
    expect(kindOf(['name', 'slug', 'rir', 'start', 'end', 'description'])).toBe('asn_range');
    expect(kindOf(['asn', 'rir', 'description'])).toBe('asn');
    expect(kindOf(['name', 'serial', 'site'])).toBeNull();
  });

  it('reads back what Download for NetBox wrote, every row a match', async () => {
    const cust = rec('vrf', { name: 'CUSTOMER-A', enforce_unique: true });
    const plan = [
      cust,
      rec('aggregate', { prefix: '10.0.0.0/8', rir: 'RFC 1918' }),
      rec('prefix', { prefix: '10.20.0.0/16', status: 'container', is_pool: false, mark_utilised: false }),
      rec('prefix', { prefix: '192.0.2.0/24', vrf: cust.id, status: 'active', is_pool: true, mark_utilised: false, note: 'customer' }),
      rec('range', { range: '10.20.1.100-10.20.1.199', status: 'active', populated: true, mark_utilised: false }),
      rec('address', { address: '10.20.1.1/24', status: 'active', dns_name: 'gw.example.net' }),
    ];
    const tables = await Promise.all(netboxFiles(plan).map((f) => passed(f.csv)));
    const files = planImport(tables, plan);
    expect(files.map((f) => f.kind)).toEqual(['vrf', 'aggregate', 'prefix', 'range', 'address']);
    expect(importCounts(files)).toEqual({ new: 0, match: 6, differ: 0, skip: 0 });
  });

  it('says New, Differ and why a row was not read', async () => {
    const plan = [rec('prefix', { prefix: '10.20.1.0/24', status: 'active', is_pool: false, mark_utilised: false })];
    const [file] = planImport([await passed('Prefix,Status,VRF,Is Pool,Description\n10.20.1.0/24,Deprecated,,,\n10.20.2.0/24,Active,,True,lab\nnot-a-net,Active,,,\n10.20.2.0/24,Active,,,')], plan);
    expect(file?.rows.map((r) => [r.label, r.state, r.says])).toEqual([
      ['10.20.1.0/24', 'differ', 'The file has a different status.'],
      ['10.20.2.0/24', 'new', ''],
      ['not-a-net', 'skip', 'Not read: its prefix is not a network.'],
      ['10.20.2.0/24', 'skip', 'Not read: it is in the files twice.'],
    ]);
    expect(file?.rows[1]?.fields).toEqual({ prefix: '10.20.2.0/24', status: 'active', is_pool: true, mark_utilised: false, note: 'lab' });
  });

  it('makes the new rows in order, naming VRFs, groups and ranges by their ids, and reports what the store refused', async () => {
    const tables = await Promise.all([
      passed('address,vrf,status\n198.51.100.1/24,LAB,active\n198.51.100.2/24,NOPE,active'),
      passed('name,rd,enforce_unique\nLAB,65000:1,true'),
      passed('group,vid,name,status\nCampus,120,users,active'),
      passed('name,slug,vid_ranges\nCampus,campus,"100-199"'),
      passed('name,slug,rir,start,end\nPrivate,private,RFC 6996,64512,65534'),
      passed('asn,rir\n65001,RFC 6996'),
    ]);
    const files = planImport(tables, []);
    const made: Array<[PlanKind, PlanFields]> = [];
    const result = await applyPlanImport(
      files,
      [],
      {
        create: async (kind, fields) => {
          made.push([kind, fields]);
          return rec(kind, fields);
        },
        update: async () => {
          throw new Error('not asked');
        },
      },
      false,
      (e) => String(e),
    );
    expect(made.map(([k]) => k)).toEqual(['vrf', 'vlan_group', 'vlan', 'address', 'asn_range', 'asn']);
    expect(made[3]?.[1].vrf).toMatch(/^01K/);
    expect(made[2]?.[1].group).toMatch(/^01K/);
    expect(made[5]?.[1].range).toMatch(/^01K/);
    expect(result).toEqual({ made: 6, changed: 0, refused: [{ label: '198.51.100.2/24', why: 'The plan has no VRF NOPE; add it, or load VRFs first.' }] });
  });

  it('reads route targets, and a VRF names its targets by value, so they load first and are linked by id', async () => {
    expect(kindOf(['name', 'tenant', 'description'], [['65000:100', '', ''], ['192.0.2.1:7', '', '']])).toBe('route_target');
    expect(kindOf(['name', 'tenant', 'description'], [['65000:100', '', ''], ['Campus', '', '']])).toBeNull();
    const tables = await Promise.all([passed('name,rd,enforce_unique,import_targets,export_targets\nCUST,65000:1,true,"65000:100,65000:200",65000:100\nODD,,false,65000:999,'), passed('name,description\n65000:100,hub\n65000:200,')]);
    const files = planImport(tables, []);
    expect(files.map((f) => f.kind)).toEqual(['vrf', 'route_target']);
    const made: Array<[PlanKind, PlanFields]> = [];
    const result = await applyPlanImport(
      files,
      [],
      {
        create: async (kind, fields) => {
          made.push([kind, fields]);
          return rec(kind, fields);
        },
        update: async () => {
          throw new Error('not asked');
        },
      },
      false,
      (e) => String(e),
    );
    expect(made.map(([k]) => k)).toEqual(['route_target', 'route_target', 'vrf']);
    expect(made[0]?.[1]).toEqual({ value: '65000:100', note: 'hub' });
    const imports = made[2]?.[1].import_targets as string[] | undefined;
    expect(imports).toHaveLength(2);
    expect(made[2]?.[1].export_targets).toEqual([imports?.[0]]);
    expect(result.refused).toEqual([{ label: 'VRF ODD', why: 'The plan has no route target 65000:999; load route targets first.' }]);
  });

  it('says a VRF differs when its route targets do, and changing it replaces the list', async () => {
    const a = rec('route_target', { value: '65000:100' });
    const b = rec('route_target', { value: '65000:200' });
    const vrf = rec('vrf', { name: 'CUST', enforce_unique: false, import_targets: [a.id, b.id], export_targets: [a.id] });
    const plan = [a, b, vrf];
    const same = planImport([await passed('name,enforce_unique,import_targets,export_targets\nCUST,false,"65000:200,65000:100",65000:100')], plan);
    expect(importCounts(same)).toEqual({ new: 0, match: 1, differ: 0, skip: 0 });
    const files = planImport([await passed('name,enforce_unique,import_targets,export_targets\nCUST,false,65000:100,')], plan);
    expect(files[0]?.rows[0]?.says).toBe('The file has a different import targets, export targets.');
    let saved: PlanFields | null = null;
    await applyPlanImport(
      files,
      plan,
      {
        create: async () => {
          throw new Error('not asked');
        },
        update: async (record, fields) => {
          saved = fields;
          return { ...record, fields };
        },
      },
      true,
      String,
    );
    expect(saved).toEqual({ name: 'CUST', enforce_unique: false, import_targets: [a.id] });
  });

  it('reads JSON saved from NetBox’s API: nested VRFs and groups by name, choices by value, VLAN ID ranges as pairs', async () => {
    const api = (results: unknown[]) => gateTable(readImport(JSON.stringify({ count: results.length, next: null, previous: null, results })), async (t) => t);
    const nested = (id: number, name: string) => ({ id, url: `https://netbox.example/api/x/${id}/`, display: name, name, description: '' });
    const tables = await Promise.all([
      api([{ id: 1, url: 'u', display: '65000:100', name: '65000:100', tenant: null, description: 'hub', comments: '', tags: [], custom_fields: {} }]),
      api([{ id: 2, url: 'u', display: 'CUST', name: 'CUST', rd: '65000:1', tenant: null, enforce_unique: true, description: '', import_targets: [nested(1, '65000:100')], export_targets: [], tags: [], custom_fields: {} }]),
      api([{ id: 3, url: 'u', display: 'Campus', name: 'Campus', slug: 'campus', scope_type: null, scope_id: null, vid_ranges: [[100, 199], [300, 310]], description: '', tags: [], custom_fields: {}, vlan_count: 1 }]),
      api([{ id: 4, url: 'u', display: 'users (120)', vid: 120, name: 'users', group: { ...nested(3, 'Campus'), slug: 'campus' }, status: { value: 'active', label: 'Active' }, description: '', tags: [], custom_fields: {} }]),
      api([
        {
          id: 5,
          url: 'u',
          display: '192.0.2.0/24',
          family: { value: 4, label: 'IPv4' },
          prefix: '192.0.2.0/24',
          vrf: { ...nested(2, 'CUST'), rd: '65000:1' },
          vlan: { id: 4, url: 'u', display: 'users', vid: 120, name: 'users', description: '' },
          status: { value: 'container', label: 'Container' },
          role: { ...nested(9, 'Customers'), slug: 'customers' },
          is_pool: false,
          mark_utilized: true,
          description: 'cust',
          tags: [],
          custom_fields: {},
          _depth: 0,
        },
      ]),
      api([{ id: 6, url: 'u', display: '198.51.100.1/24', family: { value: 4, label: 'IPv4' }, address: '198.51.100.1/24', vrf: null, status: { value: 'active', label: 'Active' }, role: { value: 'vip', label: 'VIP' }, dns_name: 'vip.example.net', description: '', tags: [], custom_fields: {} }]),
      api([{ id: 7, url: 'u', display: 'AS65001', asn: 65001, rir: { ...nested(8, 'RFC 6996'), slug: 'rfc-6996' }, description: '', tags: [], custom_fields: {} }]),
    ]);
    const files = planImport(tables, []);
    expect(files.map((f) => f.kind)).toEqual(['route_target', 'vrf', 'vlan_group', 'vlan', 'prefix', 'address', 'asn']);
    const rows = files.flatMap((f) => f.rows);
    expect(rows.every((r) => r.state === 'new')).toBe(true);
    expect(rows.map((r) => r.fields)).toEqual([
      { value: '65000:100', note: 'hub' },
      { name: 'CUST', enforce_unique: true, route_distinguisher: '65000:1' },
      { name: 'Campus', vid_ranges: ['100-199', '300-310'] },
      { vid: '120', name: 'users', status: 'active' },
      { prefix: '192.0.2.0/24', status: 'container', is_pool: false, mark_utilised: true, role: 'Customers', note: 'cust' },
      { address: '198.51.100.1/24', status: 'active', role: 'vip', dns_name: 'vip.example.net' },
      { asn: '65001' },
    ]);
    expect(rows[1]?.refs).toEqual({ imports: ['65000:100'], exports: [] });
    expect(rows[3]?.refs).toEqual({ group: 'Campus' });
    expect(rows[4]?.refs).toEqual({ vrf: 'CUST' });
  });

  it('reads back what Download for NetBox wrote, route targets and a VRF’s targets included', async () => {
    const a = rec('route_target', { value: '65000:100', note: 'hub' });
    const plan = [a, rec('vrf', { name: 'CUST', enforce_unique: false, import_targets: [a.id], export_targets: [a.id] })];
    const files = planImport(await Promise.all(netboxFiles(plan).map((f) => passed(f.csv))), plan);
    expect(files.map((f) => f.kind)).toEqual(['route_target', 'vrf']);
    expect(importCounts(files)).toEqual({ new: 0, match: 2, differ: 0, skip: 0 });
  });
});
