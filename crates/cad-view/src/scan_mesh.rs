//! Untextured reference surfaces in millimetres. No solid-kernel conversion.
use cad_model::Point;
use std::io::{BufRead, Read};

const MAX_VERTICES: usize = 2_000_000;
const MAX_TRIANGLES: usize = 4_000_000;

#[derive(Debug)]
pub struct Mesh {
    pub points: Vec<Point>,
    pub triangles: Vec<[usize; 3]>,
    pub low: Point,
    pub high: Point,
}

impl Mesh {
    pub fn read(input: impl BufRead, extension: &str) -> Result<Self, String> {
        let mut data = (Vec::new(), Vec::new());
        match extension.to_ascii_lowercase().as_str() {
            "obj" => obj(input, &mut data)?,
            "ply" => ply(input, &mut data)?,
            _ => return Err("Choose an OBJ or PLY mesh".into()),
        }
        let (points, triangles) = data;
        if points.is_empty() {
            return Err("The scan contains no vertices".into());
        }
        if triangles
            .iter()
            .flatten()
            .any(|&index| index >= points.len())
        {
            return Err("A face refers to a missing vertex".into());
        }
        let (mut low, mut high) = (points[0], points[0]);
        for p in &points {
            for i in 0..3 {
                low[i] = low[i].min(p[i]);
                high[i] = high[i].max(p[i]);
            }
        }
        Ok(Self {
            points,
            triangles,
            low,
            high,
        })
    }

    pub fn size(&self) -> Point {
        std::array::from_fn(|i| self.high[i] - self.low[i])
    }
}

type Data = (Vec<Point>, Vec<[usize; 3]>);

fn number(s: &str) -> Result<f64, String> {
    let n: f64 = s.parse().map_err(|_| format!("Invalid coordinate: {s}"))?;
    if !n.is_finite() || n.abs() > 1e9 {
        return Err("Scan coordinates must be finite and within ±1e9 mm".into());
    }
    Ok(n)
}

fn face(data: &mut Data, polygon: &[usize]) -> Result<(), String> {
    if polygon.len() < 3 || data.1.len() + polygon.len() - 2 > MAX_TRIANGLES {
        return Err("Invalid face or scan has too many triangles".into());
    }
    // Scan exports are triangular. Also accept convex polygon faces.
    data.1
        .extend(polygon[1..].windows(2).map(|e| [polygon[0], e[0], e[1]]));
    Ok(())
}

fn obj(input: impl BufRead, data: &mut Data) -> Result<(), String> {
    for line in input.lines() {
        let line = line.map_err(|e| e.to_string())?;
        let mut fields = line.split('#').next().unwrap_or("").split_whitespace();
        match fields.next() {
            Some("v") => {
                if data.0.len() == MAX_VERTICES {
                    return Err("Scan has too many vertices".into());
                }
                let mut point = [0.; 3];
                for coordinate in &mut point {
                    *coordinate = number(fields.next().ok_or("Incomplete OBJ vertex")?)?;
                }
                data.0.push(point);
            }
            Some("f") => {
                let polygon = fields
                    .map(|token| {
                        let index: isize = token
                            .split('/')
                            .next()
                            .unwrap_or("")
                            .parse()
                            .map_err(|_| "Invalid OBJ face index")?;
                        let offset = if index < 0 {
                            data.0.len() as isize + index
                        } else {
                            index - 1
                        };
                        usize::try_from(offset).map_err(|_| "Invalid OBJ face index")
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                face(data, &polygon)?;
            }
            _ => {}
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Encoding {
    Ascii,
    Little,
    Big,
}

#[derive(Clone, Copy)]
enum Scalar {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

impl Scalar {
    fn parse(name: &str) -> Result<Self, String> {
        use Scalar::*;
        match name {
            "char" | "int8" => Ok(I8),
            "uchar" | "uint8" => Ok(U8),
            "short" | "int16" => Ok(I16),
            "ushort" | "uint16" => Ok(U16),
            "int" | "int32" => Ok(I32),
            "uint" | "uint32" => Ok(U32),
            "float" | "float32" => Ok(F32),
            "double" | "float64" => Ok(F64),
            _ => Err(format!("Unsupported PLY property type: {name}")),
        }
    }

    fn binary(self, input: &mut impl Read, encoding: Encoding) -> Result<f64, String> {
        macro_rules! read {
            ($t:ty) => {{
                let mut bytes = [0; std::mem::size_of::<$t>()];
                input.read_exact(&mut bytes).map_err(|e| e.to_string())?;
                if matches!(encoding, Encoding::Little) {
                    <$t>::from_le_bytes(bytes) as f64
                } else {
                    <$t>::from_be_bytes(bytes) as f64
                }
            }};
        }
        Ok(match self {
            Self::I8 => read!(i8),
            Self::U8 => read!(u8),
            Self::I16 => read!(i16),
            Self::U16 => read!(u16),
            Self::I32 => read!(i32),
            Self::U32 => read!(u32),
            Self::F32 => read!(f32),
            Self::F64 => read!(f64),
        })
    }
}

enum Property {
    Value(Scalar, String),
    List(Scalar, Scalar, String),
}
type Element = (String, usize, Vec<Property>);

fn ply(mut input: impl BufRead, data: &mut Data) -> Result<(), String> {
    let mut line = String::new();
    input.read_line(&mut line).map_err(|e| e.to_string())?;
    if line.trim() != "ply" {
        return Err("Missing PLY header".into());
    }
    let mut encoding = None;
    let mut elements: Vec<Element> = Vec::new();
    loop {
        line.clear();
        if input.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Err("Incomplete PLY header".into());
        }
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields.as_slice() {
            ["format", format, "1.0"] => {
                encoding = Some(match *format {
                    "ascii" => Encoding::Ascii,
                    "binary_little_endian" => Encoding::Little,
                    "binary_big_endian" => Encoding::Big,
                    _ => return Err("Unsupported PLY encoding".into()),
                })
            }
            ["element", name, count] => {
                let count: usize = count.parse().map_err(|_| "Invalid PLY element count")?;
                if count > MAX_TRIANGLES || (*name == "vertex" && count > MAX_VERTICES) {
                    return Err("PLY element has too many entries".into());
                }
                elements.push((name.to_string(), count, Vec::new()));
            }
            ["property", "list", count, kind, name] => elements
                .last_mut()
                .ok_or("PLY property has no element")?
                .2
                .push(Property::List(
                    Scalar::parse(count)?,
                    Scalar::parse(kind)?,
                    name.to_string(),
                )),
            ["property", kind, name] => elements
                .last_mut()
                .ok_or("PLY property has no element")?
                .2
                .push(Property::Value(Scalar::parse(kind)?, name.to_string())),
            ["end_header"] => break,
            ["comment" | "obj_info", ..] | [] => {}
            _ => return Err("Unsupported PLY header entry".into()),
        }
    }
    let encoding = encoding.ok_or("PLY format is missing")?;
    for (element, count, properties) in elements {
        for _ in 0..count {
            line.clear();
            if matches!(encoding, Encoding::Ascii) {
                input.read_line(&mut line).map_err(|e| e.to_string())?;
            }
            let mut fields = line.split_whitespace();
            let mut read = |kind: Scalar| {
                if matches!(encoding, Encoding::Ascii) {
                    fields
                        .next()
                        .ok_or_else(|| "Incomplete PLY row".into())
                        .and_then(|value| value.parse().map_err(|_| "Invalid PLY number".into()))
                } else {
                    kind.binary(&mut input, encoding)
                }
            };
            let mut point = [f64::NAN; 3];
            for property in &properties {
                match property {
                    Property::Value(kind, name) => {
                        let v = read(*kind)?;
                        if let ("vertex", Some(axis)) = (
                            element.as_str(),
                            ["x", "y", "z"].iter().position(|k| *k == name),
                        ) {
                            point[axis] = v;
                        }
                    }
                    Property::List(count, kind, name) => {
                        let count = index(read(*count)?, 65_536)?;
                        if element == "face"
                            && matches!(name.as_str(), "vertex_indices" | "vertex_index")
                        {
                            let polygon = (0..count)
                                .map(|_| index(read(*kind)?, MAX_VERTICES))
                                .collect::<Result<Vec<_>, _>>()?;
                            face(data, &polygon)?;
                        } else {
                            for _ in 0..count {
                                read(*kind)?;
                            }
                        }
                    }
                }
            }
            if element == "vertex" {
                if data.0.len() == MAX_VERTICES
                    || point.iter().any(|p| !p.is_finite() || p.abs() > 1e9)
                {
                    return Err("Invalid PLY vertex coordinates or too many vertices".into());
                }
                data.0.push(point);
            }
        }
    }
    Ok(())
}

fn index(value: f64, max: usize) -> Result<usize, String> {
    if value.is_finite() && value >= 0. && value <= max as f64 && value.fract() == 0. {
        Ok(value as usize)
    } else {
        Err("Invalid PLY list length or index".into())
    }
}
