//! A scan's picture out of a print PDF, for reading as a picture (cam-plan "Plan - Reading
//! scanned prints"): the stored JPEG passed through as it is, other pictures decoded and written
//! again as PNG. Nothing here reads the drawing: it only hands the picture on.
//!
//! The stream is hostile input: sizes are checked against the picture's own width and height
//! before any pixel is made, and every decode is capped.

use lopdf::{Dictionary, Document, Object, Stream};

use crate::{IoError, Result};

/// The most pixels a picture may have (a 600 dpi 24 x 36 inch sheet is about 311 million).
pub(crate) const MAX_PIXELS: u64 = 400_000_000;
/// The most bytes a picture's samples may inflate to.
const MAX_SAMPLE_BYTES: usize = 512 << 20;

/// A picture ready to write.
pub(crate) struct Decoded {
    pub format: &'static str,
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Rows the stored data stopped short of (a cut-short fax), left white.
    pub short_rows: u32,
}

fn name_of<'a>(doc: &'a Document, o: &'a Object) -> Option<&'a [u8]> {
    match o {
        Object::Reference(id) => doc.get_object(*id).ok()?.as_name().ok(),
        other => other.as_name().ok(),
    }
}

fn int_of(doc: &Document, d: &Dictionary, key: &[u8]) -> Option<i64> {
    let o = d.get(key).ok()?;
    let o = match o {
        Object::Reference(id) => doc.get_object(*id).ok()?,
        other => other,
    };
    o.as_i64().ok()
}

fn dict_at<'a>(doc: &'a Document, d: &'a Dictionary, key: &[u8]) -> Option<&'a Dictionary> {
    match d.get(key).ok()? {
        Object::Reference(id) => doc.get_object(*id).ok()?.as_dict().ok(),
        Object::Dictionary(d) => Some(d),
        Object::Array(a) => match a.first()? {
            Object::Reference(id) => doc.get_object(*id).ok()?.as_dict().ok(),
            Object::Dictionary(d) => Some(d),
            _ => None,
        },
        _ => None,
    }
}

/// The picture's filters, in order (a single name or an array of names).
fn filters(doc: &Document, d: &Dictionary) -> Vec<Vec<u8>> {
    match d.get(b"Filter") {
        Ok(Object::Array(a)) => a.iter().filter_map(|o| name_of(doc, o)).map(<[u8]>::to_vec).collect(),
        Ok(o) => name_of(doc, o).map(|n| vec![n.to_vec()]).unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

/// How many colour components the picture's colour space has: 1 gray, 3 RGB; others refused.
fn components(doc: &Document, d: &Dictionary) -> Option<u8> {
    let cs = d.get(b"ColorSpace").ok()?;
    let cs = match cs {
        Object::Reference(id) => doc.get_object(*id).ok()?,
        other => other,
    };
    match cs {
        Object::Name(n) if n == b"DeviceGray" || n == b"CalGray" => Some(1),
        Object::Name(n) if n == b"DeviceRGB" || n == b"CalRGB" => Some(3),
        Object::Array(a) => {
            let family = name_of(doc, a.first()?)?;
            match family {
                b"CalGray" => Some(1),
                b"CalRGB" => Some(3),
                b"ICCBased" => {
                    let profile = match a.get(1)? {
                        Object::Reference(id) => doc.get_object(*id).ok()?,
                        other => other,
                    };
                    let n = match profile {
                        Object::Stream(s) => int_of(doc, &s.dict, b"N")?,
                        _ => return None,
                    };
                    match n {
                        1 => Some(1),
                        3 => Some(3),
                        _ => None,
                    }
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn png(width: u32, height: u32, gray: bool, samples: Vec<u8>) -> Result<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    let written = if gray {
        image::GrayImage::from_raw(width, height, samples).map(|img| img.write_to(&mut out, image::ImageFormat::Png))
    } else {
        image::RgbImage::from_raw(width, height, samples).map(|img| img.write_to(&mut out, image::ImageFormat::Png))
    };
    match written {
        Some(Ok(())) => Ok(out.into_inner()),
        Some(Err(e)) => Err(IoError::Invalid(format!("the picture could not be written as PNG: {e}"))),
        None => Err(IoError::Invalid("the picture's samples do not fill its size".to_owned())),
    }
}

/// The picture's samples to PNG or its JPEG as stored.
pub(crate) fn decode(doc: &Document, stream: &Stream) -> Result<Decoded> {
    let d = &stream.dict;
    let (Some(width), Some(height)) = (int_of(doc, d, b"Width"), int_of(doc, d, b"Height")) else {
        return Err(IoError::Invalid("the picture gives no width or height".to_owned()));
    };
    let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
        return Err(IoError::Invalid("the picture's size is not a size".to_owned()));
    };
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(IoError::Invalid(format!("the picture is {width} x {height} pixels, which is not read")));
    }
    let filters = filters(doc, d);
    let last = filters.last().map(Vec::as_slice);
    match last {
        Some(b"DCTDecode") if filters.len() == 1 => {
            // Passed through as stored: a JPEG the PDF turns (Decode [1 0]) or stores as CMYK would
            // come out a negative, so it is refused rather than shown wrong.
            if inverted(d) {
                return Err(IoError::Invalid("the picture is a JPEG drawn inverted, which is not read yet".to_owned()));
            }
            if components(doc, d).is_none() {
                return Err(IoError::Invalid("the picture is a JPEG in colours other than gray or RGB (CMYK), which is not read yet".to_owned()));
            }
            return Ok(Decoded { format: "jpg", bytes: stream.content.clone(), width, height, short_rows: 0 });
        }
        Some(b"CCITTFaxDecode") if filters.len() == 1 => {
            return fax(doc, stream, width, height);
        }
        Some(b"JBIG2Decode") => return Err(IoError::Invalid("the scan is stored as JBIG2, which is not read yet".to_owned())),
        Some(b"JPXDecode") => return Err(IoError::Invalid("the scan is stored as JPEG 2000, which is not read yet".to_owned())),
        None | Some(b"FlateDecode" | b"LZWDecode" | b"RunLengthDecode" | b"ASCIIHexDecode" | b"ASCII85Decode") => {}
        Some(other) => {
            return Err(IoError::Invalid(format!("the picture's filter {} is not read", String::from_utf8_lossy(other))));
        }
    }
    let mask = matches!(d.get(b"ImageMask"), Ok(Object::Boolean(true)));
    let bits = if mask { 1 } else { int_of(doc, d, b"BitsPerComponent").unwrap_or(8) };
    let n = if mask { 1 } else { components(doc, d).ok_or_else(|| IoError::Invalid("the picture's colours are not gray or RGB".to_owned()))? };
    if bits != 1 && bits != 8 {
        return Err(IoError::Invalid(format!("the picture has {bits} bits a sample, which is not read")));
    }
    let samples = if filters.is_empty() {
        stream.content.clone()
    } else {
        stream.decompressed_content_with_limit(MAX_SAMPLE_BYTES).map_err(|e| IoError::Invalid(format!("the picture would not open: {e}")))?
    };
    let row_bytes = (width as usize * usize::from(n) * bits as usize).div_ceil(8);
    if samples.len() < row_bytes * height as usize {
        return Err(IoError::Invalid("the picture's samples are short of its size".to_owned()));
    }
    // A Decode of [1 0] turns the gray the other way; an image mask paints its 0 bits black.
    let inverted = inverted(d);
    let pixels = if bits == 1 {
        let mut out = Vec::with_capacity(width as usize * height as usize);
        for row in samples.chunks(row_bytes).take(height as usize) {
            for x in 0..width as usize {
                let bit = (row[x / 8] >> (7 - x % 8)) & 1 == 1;
                out.push(if bit != inverted { 255 } else { 0 });
            }
        }
        out
    } else {
        let mut out: Vec<u8> =
            samples.chunks(row_bytes).take(height as usize).flat_map(|r| r[..width as usize * usize::from(n)].iter().copied()).collect();
        if inverted {
            out.iter_mut().for_each(|v| *v = 255 - *v);
        }
        out
    };
    Ok(Decoded { format: "png", bytes: png(width, height, n == 1, pixels)?, width, height, short_rows: 0 })
}

/// A Decode array that turns the samples the other way (`[1 0]`).
fn inverted(d: &Dictionary) -> bool {
    matches!(d.get(b"Decode"), Ok(Object::Array(a)) if a.first().and_then(|o| o.as_float().ok()).is_some_and(|v| v > 0.5))
}

/// A CCITT Group 4 fax picture (most black-and-white scans) to PNG. Group 3, and the
/// EncodedByteAlign and EndOfLine variants, are refused by name: they are not tried here.
fn fax(doc: &Document, stream: &Stream, width: u32, height: u32) -> Result<Decoded> {
    let params = dict_at(doc, &stream.dict, b"DecodeParms");
    let get = |key: &[u8]| params.and_then(|p| int_of(doc, p, key));
    let flag = |key: &[u8]| params.is_some_and(|p| matches!(p.get(key), Ok(Object::Boolean(true))));
    if get(b"K").unwrap_or(0) >= 0 {
        return Err(IoError::Invalid("the fax picture is Group 3, which is not read yet".to_owned()));
    }
    if flag(b"EncodedByteAlign") || flag(b"EndOfLine") {
        return Err(IoError::Invalid("the fax picture is byte-aligned or has end-of-line codes, which is not read yet".to_owned()));
    }
    let columns = get(b"Columns").unwrap_or(1728);
    let (Ok(columns), Ok(rows)) = (u16::try_from(columns), u16::try_from(height)) else {
        return Err(IoError::Invalid("the fax picture is too big to read".to_owned()));
    };
    if u32::from(columns) != width {
        return Err(IoError::Invalid("the fax picture's columns are not its width".to_owned()));
    }
    let mut pixels: Vec<u8> = Vec::with_capacity(width as usize * height as usize);
    let mut lines = 0u32;
    let mut take = |transitions: &[u16]| {
        if lines < height {
            pixels.extend(fax::decoder::pels(transitions, columns).map(|c| if c == fax::Color::Black { 0 } else { 255 }));
            lines += 1;
        }
    };
    let _ = fax::decoder::decode_g4(stream.content.iter().copied(), columns, Some(rows), &mut take);
    if lines == 0 {
        return Err(IoError::Invalid("the fax picture would not decode".to_owned()));
    }
    // Short of its rows (a broken or cut-short scan): the rest is left white and counted.
    let short_rows = height - lines;
    pixels.resize(width as usize * height as usize, 255);
    // A decoder's black is black whatever BlackIs1 says of the samples; only a Decode of [1 0] turns it.
    if inverted(&stream.dict) {
        pixels.iter_mut().for_each(|v| *v = 255 - *v);
    }
    Ok(Decoded { format: "png", bytes: png(width, height, true, pixels)?, width, height, short_rows })
}
