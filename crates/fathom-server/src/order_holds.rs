//! Two open orders holding the same thing (ADR-0084 decision 18, r105): which holds meet another
//! order's, and which holds a device or port someone is about to pick would meet. The rule is
//! [`Ref::meets`]; this only applies it to what [`crate::orders::held`] lists. It warns and never
//! blocks, as the plan clashes do.

use fathom_orders::engine::Ref;

use crate::orders::HeldBy;

/// At most this many things are asked about at once (a device and its ports).
pub const MAX_ASKED: usize = 512;

fn held_ref(h: &HeldBy) -> Ref {
    Ref {
        design: h.design.clone(),
        device: h.device.clone(),
        port: h.port.clone(),
    }
}

/// For each hold, the holds of other orders it meets, by place in `held`.
pub fn meets(held: &[HeldBy]) -> Vec<Vec<usize>> {
    let refs: Vec<Ref> = held.iter().map(held_ref).collect();
    held.iter()
        .zip(&refs)
        .map(|(h, r)| {
            held.iter()
                .zip(&refs)
                .enumerate()
                .filter(|(_, (o, or))| o.order != h.order && r.meets(or))
                .map(|(j, _)| j)
                .collect()
        })
        .collect()
}

/// For each thing asked about, the holds it would meet, leaving out the order `except` (the one
/// whose answer is being changed), by place in `held`.
pub fn meeting(held: &[HeldBy], asked: &[Ref], except: Option<&str>) -> Vec<Vec<usize>> {
    let refs: Vec<Ref> = held.iter().map(held_ref).collect();
    asked
        .iter()
        .map(|a| {
            held.iter()
                .zip(&refs)
                .enumerate()
                .filter(|(_, (h, r))| Some(h.order.as_str()) != except && a.meets(r))
                .map(|(j, _)| j)
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hold(order: &str, device: &str, port: Option<&str>) -> HeldBy {
        HeldBy {
            order: order.into(),
            number: 1,
            code: None,
            name: "DIA".into(),
            job: "port".into(),
            job_name: "Pick the edge port".into(),
            team: "T".into(),
            field: "edge_port".into(),
            design: "D".into(),
            device: device.into(),
            port: port.map(Into::into),
        }
    }

    #[test]
    fn holds_meet_only_another_orders_hold_on_the_same_thing() {
        let held = [
            hold("O1", "pe1", Some("Et49")),
            hold("O2", "pe1", Some("Et49")),
            hold("O3", "pe1", Some("Et50")),
            hold("O4", "pe1", None),
            hold("O1", "pe1", None),
        ];
        let m = meets(&held);
        assert_eq!(m[0], vec![1, 3], "not its own order's device hold");
        assert_eq!(m[1], vec![0, 3, 4]);
        assert_eq!(m[2], vec![3, 4], "another port meets only the device holds");
        assert_eq!(m[3], vec![0, 1, 2, 4]);
    }

    #[test]
    fn a_pick_meets_the_holds_on_it_except_its_own_orders() {
        let held = [hold("O1", "pe1", Some("Et49")), hold("O2", "pe1", None)];
        let asked = |port: Option<&str>| Ref {
            design: "D".into(),
            device: "pe1".into(),
            port: port.map(Into::into),
        };
        let m = meeting(
            &held,
            &[asked(Some("Et49")), asked(Some("Et1")), asked(None)],
            None,
        );
        assert_eq!(m, vec![vec![0, 1], vec![1], vec![0, 1]]);
        let m = meeting(&held, &[asked(Some("Et49"))], Some("O2"));
        assert_eq!(m, vec![vec![0]]);
    }
}
