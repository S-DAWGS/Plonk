//! One table of what each simulation assumes and how far to trust it.
//! The panels show `headline` as a small grey line with a "?" for the rest,
//! and docs/SIMULATION.md has one section per row.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sim {
    Airflow,
    Inlet,
    Stress,
    #[cfg_attr(not(test), allow(dead_code))]
    PrintStrength,
    Buckling,
    Pipe,
    Heat,
    HeatField,
    Flex,
    Tipping,
    Circuit,
    Motion,
    Fit,
}

#[cfg(test)]
pub const ALL: [Sim; 13] = [
    Sim::Airflow,
    Sim::Inlet,
    Sim::Stress,
    Sim::PrintStrength,
    Sim::Buckling,
    Sim::Pipe,
    Sim::Heat,
    Sim::HeatField,
    Sim::Flex,
    Sim::Tipping,
    Sim::Circuit,
    Sim::Motion,
    Sim::Fit,
];

pub struct Trust {
    /// One plain line: the assumptions and the expected accuracy.
    pub headline: &'static str,
    /// Two or three more lines shown on hover.
    pub more: &'static str,
    /// Section title in docs/SIMULATION.md.
    pub docs: &'static str,
}

pub fn trust(sim: Sim) -> Trust {
    match sim {
        Sim::Airflow => Trust {
            headline: "Coarse air-flow picture, low speeds, no turbulence. Shape of the flow only.",
            more: "Lattice Boltzmann on a 12 or 16 cell grid, air at 1.5e-5 m2/s.\nThin features can vanish on the grid.\nDo not read drag or forces as real numbers.",
            docs: "Airflow",
        },
        Sim::Inlet => Trust {
            headline: "Straight-line trajectories to first contact. A drawing aid, not physics.",
            more: "No pressure, drag, bounce or splash.\nSpeed only sets the animation.\nUse Pipe or Airflow for real flow.",
            docs: "Inlet",
        },
        Sim::Stress => Trust {
            headline: "Linear elastic, small bending, voxel mesh. Deflection about -10 % to +5 %.",
            more: "Stiffness only, no yielding, buckling or contact.\nThe clamp edge shows a stress spike that depends on the grid.\nRaise the resolution until the number stops moving.",
            docs: "Stress",
        },
        Sim::PrintStrength => Trust {
            headline: "Layered, orthotropic estimate from coupon data. Strength within about +/-30 %.",
            more: "Uses PLA/PETG coupon values, your infill, walls and skins.\nFirst-failure load is a scaled linear result, not a break test.\nCheck important parts with a real print.",
            docs: "Print strength",
        },
        Sim::Buckling => Trust {
            headline: "Ideal straight round column, elastic, centred load. An upper bound, not a safe load.",
            more: "Euler load = pi^2 E I / (K L)^2 with the end-condition factor K.\nReal posts are crooked and creep, so keep well below it.\nIgnores print layers, short columns and material failure.",
            docs: "Euler buckling",
        },
        Sim::Pipe => Trust {
            headline: "Steady, straight, round pipe, laminar (Re under 2300). Within 0.1 %.",
            more: "Hagen-Poiseuille flow, no bends, fittings or roughness.\nRefuses turbulent cases.\nNewtonian fluid at one temperature.",
            docs: "Pipe",
        },
        Sim::Heat => Trust {
            headline: "Steady or warm-up, still air, lumped parts. Temperature rise about +/-30 %.",
            more: "Each body is one temperature; textbook film and wall formulas.\nVents use chimney flow, fans a fixed flow.\nGood for safe or not, not for the last degree.",
            docs: "Heat",
        },
        Sim::HeatField => Trust {
            headline: "Steady state, 2-4 mm grid, still ambient air. Peak rise about +/-20 %.",
            more: "Lattice solver with buoyancy; walls use PLA/PETG conductivity.\nPCB is bulk FR-4, no copper or contact resistance.\nGrid steps are iterations, not seconds.",
            docs: "Heat field",
        },
        Sim::Flex => Trust {
            headline: "Uniform rectangular beam, one clamped end. First frequency about +/-5 %.",
            more: "Rayleigh estimate with 0.236 of the beam mass plus your tip mass.\nNo damping, no clamp flex, no holes or tapers.\nPrinted parts vary with orientation.",
            docs: "Flex",
        },
        Sim::Tipping => Trust {
            headline: "Gravity only, level surface, even density. Angle is exact for that model.",
            more: "Angle = atan(half base / height of centre of mass).\nIgnores friction, cable pulls and added mass.\nHollow or uneven parts move the real centre.",
            docs: "Tipping",
        },
        Sim::Circuit => Trust {
            headline: "DC only, ideal parts and wires. Voltages within about 1 %, power within 5 %.",
            more: "Capacitors are open, nothing changes over time.\nDiodes and regulators use simple curves.\nChecks parts against library ratings, not noise or timing.",
            docs: "Circuit test",
        },
        Sim::Motion => Trust {
            headline: "Rigid parts on a fixed hinge or slider. Gaps exact to the mesh.",
            more: "Level track, no friction or wheel inertia for Release.\nCollisions use the tessellated shape.\nNo flex, no printer tolerance.",
            docs: "Motion",
        },
        Sim::Fit => Trust {
            headline: "Gap from your own measured prints. Only as good as the caliper.",
            more: "Expected gap = modelled gap minus the printer error you measured.\nOne printer, one material, one setting.\nRe-measure after any slicer change.",
            docs: "Fit check",
        },
    }
}

/// A small grey "Assumes: ..." line with a "?" that explains more on hover.
pub fn assumes_line(ui: &mut egui::Ui, sim: Sim) {
    let t = trust(sim);
    ui.horizontal_wrapped(|ui| {
        ui.weak(egui::RichText::new(format!("Assumes: {}", t.headline)).small());
        ui.weak("?").on_hover_text(format!("{}\nMore: docs/SIMULATION.md, {}", t.more, t.docs));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_simulation_has_a_short_line_and_two_or_three_more() {
        for sim in ALL {
            let t = trust(sim);
            assert!(t.headline.len() <= 100, "{sim:?} headline is too long");
            let lines = t.more.lines().count();
            assert!((2..=3).contains(&lines), "{sim:?} has {lines} extra lines");
            assert!(!t.docs.is_empty());
        }
    }

    #[test]
    fn the_docs_page_has_a_section_for_every_row() {
        let page = include_str!("../../../docs/SIMULATION.md");
        for sim in ALL {
            let heading = format!("### Trust: {}", trust(sim).docs);
            assert!(page.contains(&heading), "missing {heading}");
        }
    }
}
