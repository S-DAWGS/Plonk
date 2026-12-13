//! A starter library of common hobby parts with real sizes, and part heights
//! for footprints read from KiCad files (which don't say how tall a part is).
//!
//! Names follow KiCad's standard libraries, so a board exported from Plonk
//! finds the matching footprints in KiCad.
use crate::{Footprint, NetId, Pad, PadKind, PadShape, Side, Xy};

/// The shelves of the parts picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    Passives,
    Lights,
    Semiconductors,
    Chips,
    Sensors,
    Motion,
    Connectors,
    Switches,
    Mechanical,
}

impl Category {
    pub const ALL: [Category; 9] = [
        Self::Passives,
        Self::Lights,
        Self::Semiconductors,
        Self::Chips,
        Self::Sensors,
        Self::Motion,
        Self::Connectors,
        Self::Switches,
        Self::Mechanical,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Passives => "Resistors & capacitors",
            Self::Lights => "LEDs & lights",
            Self::Semiconductors => "Diodes, transistors & regulators",
            Self::Chips => "Chips & boards",
            Self::Sensors => "Sensors",
            Self::Motion => "Motors, pumps & heaters",
            Self::Connectors => "Connectors & power",
            Self::Switches => "Switches & buttons",
            Self::Mechanical => "Mechanical",
        }
    }
}

/// What a part can take before it's damaged. `None` means "not a limit
/// worth checking".
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ratings {
    /// Most current through it (A).
    pub amps: Option<f64>,
    /// Most heat it can shed with no heatsink (W).
    pub watts: Option<f64>,
    /// Most voltage across it, or into it for a regulator (V).
    pub volts: Option<f64>,
}

const fn rated(amps: f64, watts: f64, volts: f64) -> Ratings {
    Ratings {
        amps: positive(amps),
        watts: positive(watts),
        volts: positive(volts),
    }
}

const fn positive(v: f64) -> Option<f64> {
    if v > 0. {
        Some(v)
    } else {
        None
    }
}

/// One entry of the parts picker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Info {
    /// The name `part` takes: "R_0805".
    pub id: &'static str,
    /// What it is, for people: "Resistor, 0805".
    pub title: &'static str,
    pub category: Category,
    pub ratings: Ratings,
}

const fn info(id: &'static str, title: &'static str, category: Category, ratings: Ratings) -> Info {
    Info {
        id,
        title,
        category,
        ratings,
    }
}

use Category::*;

/// Parts `part` can make, with what they are and what they can take.
pub const PARTS: &[Info] = &[
    info("R_0805", "Resistor, 0805", Passives, rated(0., 0.125, 150.)),
    info("R_0603", "Resistor, 0603", Passives, rated(0., 0.1, 75.)),
    info("C_0805", "Capacitor, 0805", Passives, rated(0., 0., 25.)),
    info("C_0603", "Capacitor, 0603", Passives, rated(0., 0., 16.)),
    info("LED_0805", "LED, 0805", Lights, rated(0.025, 0., 5.)),
    info("LED_0603", "LED, 0603", Lights, rated(0.02, 0., 5.)),
    info("LED_5mm", "LED, 5 mm through-hole", Lights, rated(0.025, 0., 5.)),
    info("D_SOD-123", "Diode 1N4148W", Semiconductors, rated(0.3, 0.4, 75.)),
    info("D_SMA", "Schottky diode SS14", Semiconductors, rated(1., 1., 40.)),
    info("2N7002", "MOSFET 2N7002 (switch)", Semiconductors, rated(0.3, 0.35, 60.)),
    info("SOT-23", "Small transistor or regulator", Semiconductors, rated(0., 0., 0.)),
    info("AMS1117", "Regulator AMS1117-3.3", Semiconductors, rated(1., 1., 15.)),
    info("TO-220", "Regulator 7805, TO-220", Semiconductors, rated(1.5, 2., 35.)),
    info("SOIC-8", "8-pin chip", Chips, rated(0., 0., 0.)),
    info("RPi_Pico", "Raspberry Pi Pico", Chips, rated(0., 0., 5.5)),
    info("XIAO_ESP32C3", "Seeed XIAO ESP32-C3", Chips, rated(0., 0., 5.5)),
    info("USB_C_Power", "USB-C socket (power only)", Connectors, rated(3., 0., 0.)),
    info("BarrelJack", "DC barrel jack, 5.5 × 2.1 mm", Connectors, rated(2., 0., 0.)),
    info("JST_PH_2", "JST-PH 2-pin (battery)", Connectors, rated(2., 0., 0.)),
    info("TerminalBlock_2", "Screw terminal, 2-pin", Connectors, rated(10., 0., 0.)),
    info("PinHeader_1x04", "4-pin header, 2.54 mm", Connectors, rated(3., 0., 0.)),
    info("PinHeader_1x06", "6-pin header, 2.54 mm", Connectors, rated(3., 0., 0.)),
    info("Button_6mm", "Push button, 6 × 6 mm", Switches, rated(0.05, 0., 12.)),
    info("MountingHole_M3", "M3 mounting hole", Mechanical, rated(0., 0., 0.)),
    // Modules and wired parts (a C-41 film developer's kit). Their 3D shape is
    // a plain box the size of the real thing.
    info("R_Axial", "Resistor, through-hole ¼ W", Passives, rated(0., 0.25, 250.)),
    info("ESP32_DevKitC", "ESP32-WROOM-32 DevKitC (38 pins)", Chips, rated(0., 0., 6.)),
    info("PCA9685_Servo", "Adafruit PCA9685 16-channel servo driver", Chips, rated(0., 0., 6.)),
    info("TB6612_Pololu", "Pololu TB6612FNG motor driver carrier (#713)", Chips, rated(1.2, 0., 13.5)),
    info("MOSFET_30A", "30 A MOSFET switch module (XY-MOS)", Chips, rated(15., 0., 36.)),
    info("MOSFET_D4184", "D4184 MOSFET switch module", Chips, rated(0., 0., 36.)),
    info("DS18B20_Probe", "DS18B20 waterproof temperature probe", Sensors, rated(0., 0., 5.5)),
    info("A3144", "A3144 hall sensor (float switch)", Sensors, rated(0.025, 0., 24.)),
    info("Servo_MG90S", "TowerPro MG90S servo", Motion, rated(0., 0., 6.)),
    info("Motor_JGA25-370", "JGA25-370 12 V 60 RPM gear motor", Motion, rated(0., 0., 12.)),
    info("Pump_R385", "R385 12 V diaphragm pump", Motion, rated(0., 0., 12.)),
    info("Heater_12V", "12 V immersion water heater", Motion, rated(0., 0., 12.)),
    info("LRS-200-12", "Mean Well LRS-200-12 power supply (12 V 17 A)", Connectors, rated(17., 0., 264.)),
    info("XL4015_Buck", "XL4015 5 A buck converter", Connectors, rated(5., 0., 36.)),
    info("Fuse_Inline", "Inline blade fuse holder", Connectors, rated(30., 0., 32.)),
];

/// The picker entry for `id`.
pub fn info_for(id: &str) -> Option<&'static Info> {
    PARTS.iter().find(|p| p.id == id)
}

/// Parts whose id or title contains `search` (any case), shelf by shelf.
pub fn find(search: &str) -> Vec<(Category, Vec<&'static Info>)> {
    let search = search.trim().to_lowercase();
    Category::ALL
        .into_iter()
        .map(|c| {
            let parts = PARTS
                .iter()
                .filter(|p| {
                    p.category == c
                        && (p.id.to_lowercase().contains(&search)
                            || p.title.to_lowercase().contains(&search))
                })
                .collect::<Vec<_>>();
            (c, parts)
        })
        .filter(|(_, parts)| !parts.is_empty())
        .collect()
}

fn pad(number: &str, kind: PadKind, shape: PadShape, at: Xy, size: Xy, drill: Option<f64>) -> Pad {
    Pad {
        number: number.into(),
        kind,
        shape,
        at,
        rotation_deg: 0.,
        size,
        drill,
        net: NetId(0),
    }
}

fn smd(number: &str, at: Xy, size: Xy) -> Pad {
    pad(number, PadKind::Smd, PadShape::RoundRect, at, size, None)
}

fn through(number: usize, at: Xy, size: f64, drill: f64) -> Pad {
    let shape = if number == 1 {
        PadShape::Rect
    } else {
        PadShape::Circle
    };
    pad(
        &number.to_string(),
        PadKind::ThroughHole,
        shape,
        at,
        [size, size],
        Some(drill),
    )
}

/// A row of `n` pins at 2.54 mm, centred on the middle pin.
fn row(n: usize, y: f64, first: usize) -> Vec<Pad> {
    (0..n)
        .map(|i| {
            let x = (i as f64 - (n as f64 - 1.) / 2.) * 2.54;
            through(first + i, [x, y], 1.7, 1.0)
        })
        .collect()
}

/// A part from [`PARTS`] at `at`, turned `rotation_deg`.
pub fn part(name: &str, reference: &str, at: Xy, rotation_deg: f64) -> Option<Footprint> {
    let (lib_id, value, courtyard, height, pads): (&str, &str, (Xy, Xy), f64, Vec<Pad>) = match name
    {
        "R_0805" | "C_0805" | "LED_0805" => {
            let lib = match name {
                "R_0805" => "Resistor_SMD:R_0805_2012Metric",
                "C_0805" => "Capacitor_SMD:C_0805_2012Metric",
                _ => "LED_SMD:LED_0805_2012Metric",
            };
            let value = match name {
                "R_0805" => "10k",
                "C_0805" => "100n",
                _ => "LED",
            };
            (
                lib,
                value,
                ([-1.7, -1.0], [1.7, 1.0]),
                0.6,
                vec![
                    smd("1", [-0.95, 0.], [1.0, 1.45]),
                    smd("2", [0.95, 0.], [1.0, 1.45]),
                ],
            )
        }
        "SOT-23" => (
            "Package_TO_SOT_SMD:SOT-23",
            "SOT-23",
            ([-1.9, -1.7], [1.9, 1.7]),
            1.1,
            vec![
                smd("1", [-1.0, -0.95], [1.3, 0.6]),
                smd("2", [-1.0, 0.95], [1.3, 0.6]),
                smd("3", [1.0, 0.], [1.3, 0.6]),
            ],
        ),
        "SOIC-8" => (
            "Package_SO:SOIC-8_3.9x4.9mm_P1.27mm",
            "SOIC-8",
            ([-3.7, -2.7], [3.7, 2.7]),
            1.75,
            (0..8)
                .map(|i| {
                    let (x, y) = if i < 4 {
                        (-2.475, 1.905 - 1.27 * i as f64)
                    } else {
                        (2.475, -1.905 + 1.27 * (i - 4) as f64)
                    };
                    smd(&(i + 1).to_string(), [x, y], [1.95, 0.6])
                })
                .collect(),
        ),
        "PinHeader_1x04" | "PinHeader_1x06" => {
            let n = if name.ends_with("04") { 4 } else { 6 };
            let half = n as f64 * 1.27 + 0.5;
            (
                if n == 4 {
                    "Connector_PinHeader_2.54mm:PinHeader_1x04_P2.54mm_Vertical"
                } else {
                    "Connector_PinHeader_2.54mm:PinHeader_1x06_P2.54mm_Vertical"
                },
                "Conn",
                ([-half, -1.8], [half, 1.8]),
                8.5,
                row(n, 0., 1),
            )
        }
        "USB_C_Power" => (
            "Connector_USB:USB_C_Receptacle_GCT_USB4125-xx-x_6P_TopMnt_Horizontal",
            "USB-C",
            // The socket's mouth is at the top edge (+Y), to sit on the board edge.
            ([-4.6, -4.2], [4.6, 3.6]),
            3.3,
            vec![
                smd("A9", [-1.52, -2.6], [0.7, 1.2]),
                smd("A5", [-0.5, -2.6], [0.7, 1.2]),
                smd("B5", [0.5, -2.6], [0.7, 1.2]),
                smd("B9", [1.52, -2.6], [0.7, 1.2]),
                smd("A12", [-3.2, -2.6], [0.8, 1.2]),
                smd("B12", [3.2, -2.6], [0.8, 1.2]),
                pad(
                    "S1",
                    PadKind::ThroughHole,
                    PadShape::Oval,
                    [-4.32, 1.0],
                    [1.0, 2.1],
                    Some(0.6),
                ),
                pad(
                    "S1",
                    PadKind::ThroughHole,
                    PadShape::Oval,
                    [4.32, 1.0],
                    [1.0, 2.1],
                    Some(0.6),
                ),
            ],
        ),
        "BarrelJack" => (
            "Connector_BarrelJack:BarrelJack_Horizontal",
            "DC 5.5x2.1",
            ([-4.75, -14.5], [4.75, 0.5]),
            11.0,
            vec![
                pad(
                    "1",
                    PadKind::ThroughHole,
                    PadShape::Rect,
                    [0., 0.],
                    [3.5, 3.5],
                    Some(2.0),
                ),
                pad(
                    "2",
                    PadKind::ThroughHole,
                    PadShape::Oval,
                    [0., -6.0],
                    [3.0, 3.5],
                    Some(1.8),
                ),
                pad(
                    "3",
                    PadKind::ThroughHole,
                    PadShape::Oval,
                    [4.7, -3.0],
                    [3.5, 3.0],
                    Some(1.8),
                ),
            ],
        ),
        "Button_6mm" => (
            "Button_Switch_THT:SW_PUSH_6mm",
            "Button",
            ([-4.25, -3.75], [4.25, 3.75]),
            5.0,
            vec![
                through(1, [-3.25, 2.25], 2.0, 1.1),
                through(2, [3.25, 2.25], 2.0, 1.1),
                through(3, [-3.25, -2.25], 2.0, 1.1),
                through(4, [3.25, -2.25], 2.0, 1.1),
            ],
        ),
        "R_0603" | "C_0603" | "LED_0603" => (
            match name {
                "R_0603" => "Resistor_SMD:R_0603_1608Metric",
                "C_0603" => "Capacitor_SMD:C_0603_1608Metric",
                _ => "LED_SMD:LED_0603_1608Metric",
            },
            match name {
                "R_0603" => "1k",
                "C_0603" => "100n",
                _ => "LED green",
            },
            ([-1.48, -0.73], [1.48, 0.73]),
            0.5,
            vec![
                smd("1", [-0.775, 0.], [0.9, 0.95]),
                smd("2", [0.775, 0.], [0.9, 0.95]),
            ],
        ),
        "LED_5mm" => (
            "LED_THT:LED_D5.0mm",
            "LED red",
            ([-1.95, -3.25], [4.5, 3.25]),
            8.7,
            vec![
                through(1, [0., 0.], 1.8, 0.9),
                through(2, [2.54, 0.], 1.8, 0.9),
            ],
        ),
        "D_SOD-123" => (
            "Diode_SMD:D_SOD-123",
            "1N4148W",
            ([-2.35, -1.15], [2.35, 1.15]),
            1.35,
            vec![
                smd("1", [-1.65, 0.], [0.9, 1.2]),
                smd("2", [1.65, 0.], [0.9, 1.2]),
            ],
        ),
        "D_SMA" => (
            "Diode_SMD:D_SMA",
            "SS14",
            ([-3.5, -1.65], [3.5, 1.65]),
            2.3,
            vec![
                smd("1", [-2.0, 0.], [2.5, 1.8]),
                smd("2", [2.0, 0.], [2.5, 1.8]),
            ],
        ),
        "2N7002" => (
            "Package_TO_SOT_SMD:SOT-23",
            "2N7002",
            ([-1.9, -1.7], [1.9, 1.7]),
            1.1,
            vec![
                smd("1", [-1.0, -0.95], [1.3, 0.6]),
                smd("2", [-1.0, 0.95], [1.3, 0.6]),
                smd("3", [1.0, 0.], [1.3, 0.6]),
            ],
        ),
        "AMS1117" => (
            "Package_TO_SOT_SMD:SOT-223-3_TabPin2",
            "AMS1117-3.3",
            ([-4.4, -3.6], [4.4, 3.6]),
            1.8,
            vec![
                smd("1", [-3.15, 2.3], [2.0, 1.5]),
                smd("2", [-3.15, 0.], [2.0, 1.5]),
                smd("3", [-3.15, -2.3], [2.0, 1.5]),
                // The tab is pin 2 again: the output.
                smd("2", [3.15, 0.], [2.0, 3.8]),
            ],
        ),
        "XIAO_ESP32C3" => (
            "Module:Seeed_XIAO_ESP32C3",
            "XIAO ESP32C3",
            ([-9.0, -10.75], [9.0, 10.75]),
            3.5,
            (0..14)
                .map(|i| {
                    // Pins 1–7 down the left, 8–14 back up the right.
                    let (x, k) = if i < 7 { (-7.62, i) } else { (7.62, 13 - i) };
                    through(i + 1, [x, 7.62 - 2.54 * k as f64], 1.7, 1.0)
                })
                .collect(),
        ),
        "JST_PH_2" => (
            "Connector_JST:JST_PH_B2B-PH-K_1x02_P2.00mm_Vertical",
            "JST-PH",
            ([-2.45, -3.4], [4.45, 2.2]),
            6.0,
            vec![
                through(1, [0., 0.], 1.6, 0.75),
                through(2, [2., 0.], 1.6, 0.75),
            ],
        ),
        "TerminalBlock_2" => (
            "TerminalBlock_Phoenix:TerminalBlock_Phoenix_MKDS-1,5-2_1x02_P5.00mm_Horizontal",
            "Screw terminal",
            ([-3.0, -4.6], [8.0, 4.6]),
            10.0,
            vec![
                through(1, [0., 0.], 2.6, 1.3),
                through(2, [5., 0.], 2.6, 1.3),
            ],
        ),
        "TO-220" => (
            "Package_TO_SOT_THT:TO-220-3_Vertical",
            "7805",
            ([-5.5, -3.2], [5.5, 2.0]),
            16.0,
            row(3, 0., 1),
        ),
        "RPi_Pico" => (
            "MCU_RaspberryPi_and_Boards:RPi_Pico_SMD_TH",
            "Pico",
            ([-10.75, -25.75], [10.75, 25.75]),
            3.6,
            (0..40)
                .map(|i| {
                    // Pins 1–20 down the left, 21–40 back up the right.
                    let (x, k) = if i < 20 { (-8.89, i) } else { (8.89, 39 - i) };
                    through(i + 1, [x, 24.13 - 2.54 * k as f64], 1.7, 1.0)
                })
                .collect(),
        ),
        "MountingHole_M3" => (
            "MountingHole:MountingHole_3.2mm_M3",
            "M3",
            ([-3.45, -3.45], [3.45, 3.45]),
            0.,
            vec![pad(
                "",
                PadKind::Hole,
                PadShape::Circle,
                [0., 0.],
                [3.2, 3.2],
                Some(3.2),
            )],
        ),
        _ => module(name)?,
    };
    Some(Footprint {
        source: Vec::new(),
        reference: reference.into(),
        value: value.into(),
        purpose: String::new(),
        lcsc: String::new(),
        lib_id: lib_id.into(),
        at,
        rotation_deg,
        side: Side::Top,
        courtyard: Some(courtyard),
        height_mm: height,
        pads,
    })
}

type Made = (&'static str, &'static str, (Xy, Xy), f64, Vec<Pad>);

/// A column of `n` pins at 2.54 mm, pin `first` at the top (+Y), centred on Y = 0.
fn column(n: usize, x: f64, first: usize) -> Vec<Pad> {
    (0..n)
        .map(|i| {
            let y = ((n as f64 - 1.) / 2. - i as f64) * 2.54;
            through(first + i, [x, y], 1.7, 1.0)
        })
        .collect()
}

/// Big through-hole pads for wire ends and screw terminals.
fn wire(number: usize, at: Xy) -> Pad {
    through(number, at, 2.6, 1.3)
}

/// Modules and wired parts: breakout boards, motors, sensors and supplies.
/// Their courtyard and height are the real part's size, so the 3D board shows
/// a box that stands in for it.
fn module(name: &str) -> Option<Made> {
    Some(match name {
        "R_Axial" => (
            "Resistor_THT:R_Axial_DIN0207_L6.3mm_D2.5mm_P10.16mm_Horizontal",
            "4.7k",
            ([-6.2, -1.5], [6.2, 1.5]),
            2.5,
            vec![
                through(1, [-5.08, 0.], 1.6, 0.8),
                through(2, [5.08, 0.], 1.6, 0.8),
            ],
        ),
        // Espressif's DevKitC V4: two 19-pin rows an inch apart, 54.4 × 27.9 mm.
        // Standing on pin headers, it tops out about 13 mm above the board.
        "ESP32_DevKitC" => (
            "Plonk:ESP32-DevKitC-V4",
            "ESP32 DevKitC",
            ([-14.0, -27.5], [14.0, 27.5]),
            13.0,
            [column(19, -12.7, 1), column(19, 12.7, 20)].concat(),
        ),
        // Adafruit #815, 62.5 × 25.4 mm: a 6-pin header at each end, the V+
        // screw terminal, and 16 servo plugs (PWM, V+, GND) in groups of four.
        "PCA9685_Servo" => {
            let mut pads = [column(6, -29.21, 1), column(6, 29.21, 7)].concat();
            pads.push(wire(13, [-1.75, -8.0]));
            pads.push(wire(14, [1.75, -8.0]));
            for ch in 0..16 {
                let x = (ch as f64 - 7.5) * 2.54 + ((ch / 4) as f64 - 1.5) * 2.54;
                for (k, y) in [10.16, 7.62, 5.08].into_iter().enumerate() {
                    pads.push(through(15 + ch * 3 + k, [x, y], 1.7, 1.0));
                }
            }
            (
                "Plonk:Adafruit_PCA9685_Servo_Driver",
                "PCA9685",
                ([-31.25, -12.7], [31.25, 12.7]),
                11.0,
                pads,
            )
        }
        // Pololu #713, 15.2 × 20.3 mm: power and motors down one side,
        // control pins down the other.
        "TB6612_Pololu" => (
            "Plonk:Pololu_TB6612FNG_Carrier",
            "TB6612FNG",
            ([-7.62, -10.16], [7.62, 10.16]),
            3.0,
            [column(8, -6.35, 1), column(8, 6.35, 9)].concat(),
        ),
        // 34 × 17 × 12 mm boards: supply in at one end, load out at the
        // other, and the trigger input along the side.
        "MOSFET_30A" | "MOSFET_D4184" => (
            if name == "MOSFET_30A" {
                "Plonk:MOSFET_Module_XY-MOS"
            } else {
                "Plonk:MOSFET_Module_D4184"
            },
            if name == "MOSFET_30A" { "30A MOSFET" } else { "D4184" },
            ([-17.0, -8.5], [17.0, 8.5]),
            12.0,
            vec![
                wire(1, [-14.0, 2.5]),
                wire(2, [-14.0, -2.5]),
                wire(3, [-1.75, -5.5]),
                wire(4, [14.0, 2.5]),
                wire(5, [14.0, -2.5]),
                wire(6, [1.75, -5.5]),
            ],
        ),
        // A 6 mm steel tube on a cable; the pads are the three wire ends.
        "DS18B20_Probe" => (
            "Plonk:DS18B20_Waterproof_Probe",
            "DS18B20",
            ([-3.5, -27.0], [3.5, 27.0]),
            6.0,
            (0..3)
                .map(|i| through(i + 1, [(i as f64 - 1.) * 2.54, -24.], 1.7, 1.0))
                .collect(),
        ),
        // Allegro's flat 3-lead package; KiCad's TO-92 inline pads fit it.
        "A3144" => (
            "Package_TO_SOT_THT:TO-92_Inline",
            "A3144",
            ([-1.0, -1.8], [3.6, 1.8]),
            4.0,
            (0..3)
                .map(|i| through(i + 1, [1.27 * i as f64, 0.], 1.05, 0.75))
                .collect(),
        ),
        // 32.2 mm with its mounting tabs, 12.2 mm wide, 28.5 mm to the top of
        // the output shaft. The pads are the plug: signal, +, −.
        "Servo_MG90S" => (
            "Plonk:Servo_MG90S",
            "MG90S",
            ([-16.1, -6.1], [16.1, 6.1]),
            28.5,
            column(3, -13.5, 1),
        ),
        // Lying down: 25 mm gearbox, about 58 mm long plus the shaft.
        "Motor_JGA25-370" => (
            "Plonk:Motor_JGA25-370",
            "12V 60RPM",
            ([-12.5, -35.0], [12.5, 35.0]),
            25.0,
            vec![wire(1, [-3.0, -32.0]), wire(2, [3.0, -32.0])],
        ),
        "Pump_R385" => (
            "Plonk:Pump_R385",
            "R385 12V",
            ([-20.0, -45.0], [20.0, 45.0]),
            35.0,
            vec![wire(1, [-3.5, -41.0]), wire(2, [3.5, -41.0])],
        ),
        "Heater_12V" => (
            "Plonk:Heater_Immersion_12V",
            "12V heater",
            ([-15.0, -60.0], [15.0, 60.0]),
            30.0,
            vec![wire(1, [-4.0, -56.0]), wire(2, [4.0, -56.0])],
        ),
        // 215 × 115 × 30 mm, a 9-way terminal strip (9.5 mm pitch) along one
        // short edge: L, N, FG, −V ×3, +V ×3.
        "LRS-200-12" => (
            "Plonk:MeanWell_LRS-200-12",
            "12V",
            ([-57.5, -107.5], [57.5, 107.5]),
            30.0,
            (0..9)
                .map(|i| through(i + 1, [(i as f64 - 4.) * 9.5, -102.0], 5.0, 2.5))
                .collect(),
        ),
        // The common blue 54 × 26 mm board: IN+ / IN− at one end, OUT+ / OUT−
        // at the other. Its value is the output it's set to.
        "XL4015_Buck" => (
            "Plonk:XL4015_Buck_Module",
            "5V",
            ([-27.0, -13.0], [27.0, 13.0]),
            14.0,
            vec![
                wire(1, [-24.0, 2.5]),
                wire(2, [-24.0, -2.5]),
                wire(3, [24.0, 2.5]),
                wire(4, [24.0, -2.5]),
            ],
        ),
        // An ATO blade fuse in an inline holder; its value is the fuse fitted.
        "Fuse_Inline" => (
            "Plonk:Fuse_Holder_Inline_Blade",
            "10A",
            ([-20.0, -7.0], [20.0, 7.0]),
            13.0,
            vec![wire(1, [-17.0, 0.]), wire(2, [17.0, 0.])],
        ),
        _ => return None,
    })
}

const PCA9685_PWM: [&str; 16] = [
    "PWM0", "PWM1", "PWM2", "PWM3", "PWM4", "PWM5", "PWM6", "PWM7", "PWM8", "PWM9", "PWM10",
    "PWM11", "PWM12", "PWM13", "PWM14", "PWM15",
];

/// What a module's pin is called on the real board, from its pad number.
/// `None` for parts whose pins have no names here.
pub fn pin_name(part: &str, number: &str) -> Option<&'static str> {
    let n: usize = number.parse().ok()?;
    let pick = |names: &[&'static str]| names.get(n.checked_sub(1)?).copied();
    match part {
        "ESP32_DevKitC" => pick(&[
            // J2, from the antenna end.
            "3V3", "EN", "IO36", "IO39", "IO34", "IO35", "IO32", "IO33", "IO25", "IO26", "IO27",
            "IO14", "IO12", "GND", "IO13", "SD2", "SD3", "CMD", "5V",
            // J3, from the antenna end.
            "GND", "IO23", "IO22", "TX0", "RX0", "IO21", "GND", "IO19", "IO18", "IO5", "IO17",
            "IO16", "IO4", "IO0", "IO2", "IO15", "SD1", "SD0", "CLK",
        ]),
        "PCA9685_Servo" => match n {
            1..=12 => pick(&[
                "GND", "OE", "SCL", "SDA", "VCC", "V+", "GND", "OE", "SCL", "SDA", "VCC", "V+",
            ]),
            13 => Some("V+"),
            14 => Some("GND"),
            15..=62 => Some(match (n - 15) % 3 {
                0 => PCA9685_PWM[(n - 15) / 3],
                1 => "V+",
                _ => "GND",
            }),
            _ => None,
        },
        "TB6612_Pololu" => pick(&[
            "VMOT", "VCC", "GND", "AO1", "AO2", "BO2", "BO1", "GND", "PWMA", "AIN2", "AIN1",
            "STBY", "BIN1", "BIN2", "PWMB", "GND",
        ]),
        "MOSFET_30A" => pick(&["DC+", "DC−", "TRIG", "OUT+", "OUT−", "GND"]),
        "MOSFET_D4184" => pick(&["VIN+", "VIN−", "PWM", "OUT+", "OUT−", "GND"]),
        "DS18B20_Probe" => pick(&["GND", "DQ", "VDD"]),
        "A3144" => pick(&["VCC", "GND", "OUT"]),
        "Servo_MG90S" => pick(&["PWM", "V+", "GND"]),
        "Motor_JGA25-370" => pick(&["M+", "M−"]),
        "Pump_R385" | "Heater_12V" => pick(&["+", "−"]),
        "LRS-200-12" => pick(&["L", "N", "FG", "−V", "−V", "−V", "+V", "+V", "+V"]),
        "XL4015_Buck" => pick(&["IN+", "IN−", "OUT+", "OUT−"]),
        _ => None,
    }
}

/// Compare two connector pin-name sequences in physical pin order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinOrderCheck {
    Match,
    CountMismatch { first: usize, second: usize },
    MissingName { pin: usize, first: Option<String>, second: Option<String> },
    Reordered { pin: usize, first: String, second: String },
}

pub fn compare_pin_order(first: &[Option<&str>], second: &[Option<&str>]) -> PinOrderCheck {
    if first.len() != second.len() {
        return PinOrderCheck::CountMismatch { first: first.len(), second: second.len() };
    }
    for (index, (a, b)) in first.iter().zip(second).enumerate() {
        match (a, b) {
            (Some(a), Some(b)) if a != b => return PinOrderCheck::Reordered { pin: index + 1, first: (*a).into(), second: (*b).into() },
            (None, _) | (_, None) => return PinOrderCheck::MissingName { pin: index + 1, first: a.map(|s| s.to_string()), second: b.map(|s| s.to_string()) },
            _ => {}
        }
    }
    PinOrderCheck::Match
}

/// Whether a module's pin drives its net (a supply or regulator output).
/// Only one pin of a set the board ties together counts, so wiring them all
/// up isn't taken for two outputs fighting.
pub fn drives(part: &str, number: &str) -> bool {
    matches!(
        (part, number),
        ("ESP32_DevKitC", "1") | ("LRS-200-12", "7") | ("XL4015_Buck", "3")
    )
}

/// The smallest non-zero distance between pad centres, in millimetres.
/// This is useful as a quick connector-fit check; footprints with fewer than
/// two distinct pad centres have no measurable pitch.
pub fn pitch(fp: &Footprint) -> Option<f64> {
    let mut nearest = f64::INFINITY;
    for (i, a) in fp.pads.iter().enumerate() {
        for b in &fp.pads[i + 1..] {
            let distance = (a.at[0] - b.at[0]).hypot(a.at[1] - b.at[1]);
            if distance > 1e-6 && distance < nearest {
                nearest = distance;
            }
        }
    }
    nearest.is_finite().then_some(nearest)
}

/// How tall a KiCad footprint's part usually stands, from its library name.
/// KiCad files don't say; their 3D models do, but we don't read those (yet).
pub fn height_for(lib_id: &str) -> f64 {
    let name = lib_id.rsplit(':').next().unwrap_or(lib_id);
    let has = |s: &str| name.contains(s);
    // Radial capacitors and LEDs carry their size in the name: "_D6.3mm".
    let diameter = || {
        name.split('_')
            .find_map(|p| p.strip_prefix('D')?.strip_suffix("mm")?.parse::<f64>().ok())
    };
    match () {
        _ if lib_id.starts_with("MountingHole") => 0.,
        _ if has("USB_C") || has("USB-C") => 3.3,
        _ if has("USB_Micro") => 2.7,
        _ if has("BarrelJack") => 11.,
        _ if has("PinHeader") || has("PinSocket") => 8.5,
        _ if has("TO-220") => 16.,
        _ if has("CP_Radial") => diameter().map_or(11., |d| d * 1.7),
        _ if has("LED_D5") => 8.7,
        _ if has("LED_D3") => 5.3,
        _ if has("SW_PUSH_6mm") => 5.,
        _ if has("SW_PUSH_12mm") => 7.,
        _ if has("TerminalBlock") => 10.,
        _ if has("Pico") => 3.6,
        _ if has("ESP32") => 3.2,
        _ if has("QFN") || has("DFN") => 0.9,
        _ if has("TQFP") || has("LQFP") => 1.6,
        _ if has("SOIC") || has("SO-") => 1.75,
        _ if has("SOT-223") => 1.8,
        _ if has("SOT-23") || has("SOT-323") => 1.1,
        _ if has("0402") => 0.35,
        _ if has("0603") => 0.5,
        _ if has("0805") => 0.6,
        _ if has("1206") => 0.7,
        _ => 1.5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_order_comparison_reports_match_missing_and_reordered_pins() {
        assert_eq!(compare_pin_order(&[Some("GND"), Some("VCC")], &[Some("GND"), Some("VCC")]), PinOrderCheck::Match);
        assert_eq!(compare_pin_order(&[Some("GND"), Some("VCC")], &[Some("GND")]), PinOrderCheck::CountMismatch { first: 2, second: 1 });
        assert_eq!(compare_pin_order(&[Some("GND"), None], &[Some("GND"), Some("VCC")]), PinOrderCheck::MissingName { pin: 2, first: None, second: Some("VCC".into()) });
        assert_eq!(compare_pin_order(&[Some("GND"), Some("VCC")], &[Some("VCC"), Some("GND")]), PinOrderCheck::Reordered { pin: 1, first: "GND".into(), second: "VCC".into() });
    }

    #[test]
    fn every_listed_part_can_be_made() {
        for info in PARTS {
            let name = info.id;
            let part = part(name, "X1", [0., 0.], 0.).unwrap_or_else(|| panic!("{name}"));
            assert!(!part.pads.is_empty(), "{name}");
            let (lo, hi) = part.courtyard.unwrap();
            // Every pad sits inside the courtyard.
            for p in &part.pads {
                assert!(
                    (lo[0]..=hi[0]).contains(&p.at[0]) && (lo[1]..=hi[1]).contains(&p.at[1]),
                    "{name} pad {}",
                    p.number
                );
            }
        }
        assert!(part("Nonsense", "X1", [0., 0.], 0.).is_none());
        assert_eq!(part("RPi_Pico", "U1", [0., 0.], 0.).unwrap().pads.len(), 40);
    }

    #[test]
    fn module_pins_have_their_real_names() {
        // Every pad of a named module has a name, and no two pads share a number.
        for id in [
            "ESP32_DevKitC",
            "PCA9685_Servo",
            "TB6612_Pololu",
            "MOSFET_30A",
            "MOSFET_D4184",
            "DS18B20_Probe",
            "A3144",
            "Servo_MG90S",
            "Motor_JGA25-370",
            "Pump_R385",
            "Heater_12V",
            "LRS-200-12",
            "XL4015_Buck",
        ] {
            let fp = part(id, "U1", [0., 0.], 0.).unwrap();
            let mut numbers = std::collections::BTreeSet::new();
            for p in &fp.pads {
                assert!(pin_name(id, &p.number).is_some(), "{id} pad {}", p.number);
                assert!(numbers.insert(p.number.clone()), "{id} pad {} twice", p.number);
            }
            assert_eq!(pin_name(id, &(fp.pads.len() + 1).to_string()), None, "{id}");
        }
        assert_eq!(part("ESP32_DevKitC", "U1", [0.; 2], 0.).unwrap().pads.len(), 38);
        assert_eq!(pin_name("ESP32_DevKitC", "1"), Some("3V3"));
        assert_eq!(pin_name("ESP32_DevKitC", "19"), Some("5V"));
        assert_eq!(pin_name("ESP32_DevKitC", "38"), Some("CLK"));
        assert_eq!(part("PCA9685_Servo", "U1", [0.; 2], 0.).unwrap().pads.len(), 62);
        assert_eq!(pin_name("PCA9685_Servo", "15"), Some("PWM0"));
        assert_eq!(pin_name("PCA9685_Servo", "60"), Some("PWM15"));
        assert_eq!(pin_name("PCA9685_Servo", "62"), Some("GND"));
        assert_eq!(pin_name("LRS-200-12", "7"), Some("+V"));
        assert!(drives("XL4015_Buck", "3") && !drives("XL4015_Buck", "1"));
    }

    #[test]
    fn module_boxes_are_real_sizes() {
        let size = |id: &str| {
            let fp = part(id, "U1", [0., 0.], 0.).unwrap();
            let (lo, hi) = fp.courtyard.unwrap();
            [hi[0] - lo[0], hi[1] - lo[1], fp.height_mm].map(|v| (v * 10.).round() / 10.)
        };
        assert_eq!(size("LRS-200-12"), [115., 215., 30.]);
        assert_eq!(size("PCA9685_Servo"), [62.5, 25.4, 11.]);
        assert_eq!(size("Servo_MG90S"), [32.2, 12.2, 28.5]);
        // The picker finds them by what people call them.
        let found = find("esp32");
        assert!(found.iter().any(|(_, ps)| ps.iter().any(|p| p.id == "ESP32_DevKitC")));
        assert!(find("pump").iter().any(|(c, _)| *c == Category::Motion));
    }

    #[test]
    fn pitch_reports_header_spacing_and_irregular_nearest_spacing() {
        let header = part("PinHeader_1x04", "J1", [0., 0.], 0.).unwrap();
        assert!((pitch(&header).unwrap() - 2.54).abs() < 1e-9);

        let mut irregular = header;
        irregular.pads[1].at = [0., 3.1];
        irregular.pads[2].at = [0., 7.0];
        irregular.pads[3].at = [0., 10.0];
        assert!((pitch(&irregular).unwrap() - 3.0).abs() < 1e-9);
    }

    #[test]
    fn pitch_ignores_coincident_pad_centres_and_handles_too_few_pads() {
        let mut fp = part("PinHeader_1x04", "J1", [0., 0.], 0.).unwrap();
        fp.pads.truncate(1);
        assert_eq!(pitch(&fp), None);
        fp.pads.push(fp.pads[0].clone());
        assert_eq!(pitch(&fp), None);
        let next = [fp.pads[0].at[0], fp.pads[0].at[1] + 2.54];
        fp.pads.push(smd("3", next, [1., 1.]));
        assert!((pitch(&fp).unwrap() - 2.54).abs() < 1e-9);
    }

    #[test]
    fn heights_come_from_the_name() {
        assert_eq!(height_for("Capacitor_THT:CP_Radial_D10.0mm_P5.00mm"), 17.);
        assert_eq!(height_for("Resistor_SMD:R_0805_2012Metric"), 0.6);
        assert_eq!(height_for("MountingHole:MountingHole_3.2mm_M3"), 0.);
        assert_eq!(height_for("Weird:Thing"), 1.5);
    }
}
