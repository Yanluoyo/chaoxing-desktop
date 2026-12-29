use crate::agl_table::UV2AGL;
use crate::standard_names::STANDARD_GLYPH_ORDER;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::sync::LazyLock as Lazy;
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;

const KX_SRC: &str = "⼀⼁⼂⼃⼄⼅⼆⼇⼈⼉⼊⼋⼌⼍⼎⼏⼐⼑⼒⼓⼔⼕⼖⼗⼘⼙⼚⼛⼜⼝⼞⼟⼠⼡⼢⼣⼤⼥⼦⼧⼨⼩⼪⼫⼬⼭⼮⼯⼰⼱⼲⼳⼴⼵⼶⼷⼸⼹⼺⼻⼼⼽⼾⼿⽀⽁⽂⽃⽄⽅⽆⽇⽈⽉⽊⽋⽌⽍⽎⽏⽐⽑⽒⽓⽔⽕⽖⽗⽘⽙⽚⽛⽜⽝⽞⽟⽠⽡⽢⽣⽤⽥⽦⽧⽨⽩⽪⽫⽬⽭⽮⽯⽰⽱⽲⽳⽴⽵⽶⽷⽸⽹⽺⽻⽼⽽⽾⽿⾀⾁⾂⾃⾄⾅⾆⾇⾈⾉⾊⾋⾌⾍⾎⾏⾐⾑⾒⾓⾔⾕⾖⾗⾘⾙⾚⾛⾜⾝⾞⾟⾠⾡⾢⾣⾤⾥⾦⾧⾨⾩⾪⾫⾬⾭⾮⾯⾰⾱⾲⾳⾴⾵⾶⾷⾸⾹⾺⾻⾼髙⾽⾾⾿⿀⿁⿂⿃⿄⿅⿆⿇⿈⿉⿊⿋⿌⿍⿎⿏⿐⿑⿒⿓⿔⿕⺠⻬⻩⻢⻜⻅⺟⻓";
const KX_DST: &str = "一丨丶丿乙亅二亠人儿入八冂冖冫几凵刀力勹匕匚匸十卜卩厂厶又口囗土士夂夊夕大女子宀寸小尢尸屮山巛工己巾干幺广廴廾弋弓彐彡彳心戈戶手支攴文斗斤方无日曰月木欠止歹殳毋比毛氏气水火爪父爻爿片牙牛犬玄玉瓜瓦甘生用田疋疒癶白皮皿目矛矢石示禸禾穴立竹米糸缶网羊羽老而耒耳聿肉臣自至臼舌舛舟艮色艸虍虫血行衣襾見角言谷豆豕豸貝赤走足身車辛辰辵邑酉采里金長門阜隶隹雨青非面革韋韭音頁風飛食首香馬骨高高髟鬥鬯鬲鬼魚鳥鹵鹿麥麻黃黍黑黹黽鼎鼓鼠鼻齊齒龍龜龠民齐黄马飞见母长";

static KX_MAP: Lazy<HashMap<char, char>> = Lazy::new(|| {
    assert_eq!(KX_SRC.chars().count(), KX_DST.chars().count());
    KX_SRC.chars().zip(KX_DST.chars()).collect()
});

static HASH_TO_CHAR: Lazy<HashMap<String, String>> = Lazy::new(|| {
    let raw = include_str!("../resources/font_map_table.json");
    let map: serde_json::Map<String, Value> =
        serde_json::from_str(raw).expect("font_map_table.json must be valid JSON");
    let mut inv = HashMap::with_capacity(map.len());
    for (name, val) in map {
        if let Some(h) = val.as_str() {
            inv.insert(h.to_string(), name);
        }
    }
    inv
});

fn be_u16(d: &[u8], off: usize) -> anyhow::Result<u16> {
    d.get(off..off + 2)
        .map(|s| u16::from_be_bytes([s[0], s[1]]))
        .ok_or_else(|| anyhow::anyhow!("TTF truncated at offset {off}"))
}

fn be_i16(d: &[u8], off: usize) -> anyhow::Result<i16> {
    Ok(be_u16(d, off)? as i16)
}

fn be_u32(d: &[u8], off: usize) -> anyhow::Result<u32> {
    d.get(off..off + 4)
        .map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| anyhow::anyhow!("TTF truncated at offset {off}"))
}

struct Ttf<'a> {
    data: &'a [u8],
    num_glyphs: usize,
    glyph_order: Vec<String>,
    glyf_off: usize,
    loca: Vec<usize>,
}

impl<'a> Ttf<'a> {
    fn parse(data: &'a [u8]) -> anyhow::Result<Self> {
        let sfnt_off = if data.get(0..4) == Some(b"ttcf") {
            be_u32(data, 12)? as usize
        } else {
            0usize
        };
        let num_tables = be_u16(data, sfnt_off + 4)? as usize;
        let mut tables = HashMap::new();
        for i in 0..num_tables {
            let rec = sfnt_off + 12 + 16 * i;
            let tag = [
                *data.get(rec).ok_or_else(|| anyhow::anyhow!("bad tag"))?,
                data[rec + 1],
                data[rec + 2],
                data[rec + 3],
            ];
            let off = be_u32(data, rec + 8)? as usize;
            let len = be_u32(data, rec + 12)? as usize;
            tables.insert(tag, (off, len));
        }
        let head = *tables
            .get(b"head")
            .ok_or_else(|| anyhow::anyhow!("missing head table"))?;
        let index_to_loc_long = be_i16(data, head.0 + 50)? == 1;
        let maxp = *tables
            .get(b"maxp")
            .ok_or_else(|| anyhow::anyhow!("missing maxp table"))?;
        let num_glyphs = be_u16(data, maxp.0 + 4)? as usize;
        let glyf = *tables
            .get(b"glyf")
            .ok_or_else(|| anyhow::anyhow!("missing glyf table (not a TrueType glyf font)"))?;
        let loca_tbl = *tables
            .get(b"loca")
            .ok_or_else(|| anyhow::anyhow!("missing loca table"))?;
        let loca_data = data
            .get(loca_tbl.0..loca_tbl.0 + loca_tbl.1)
            .ok_or_else(|| anyhow::anyhow!("loca out of range"))?;
        let mut loca = Vec::with_capacity(num_glyphs + 1);
        for i in 0..=num_glyphs {
            let off = if index_to_loc_long {
                be_u32(loca_data, i * 4)? as usize
            } else {
                be_u16(loca_data, i * 2)? as usize * 2
            };
            loca.push(off);
        }

        let glyph_order = Self::build_glyph_order(data, &tables, num_glyphs);
        Ok(Self {
            data,
            num_glyphs,
            glyph_order,
            glyf_off: glyf.0,
            loca,
        })
    }

    fn build_glyph_order(
        data: &[u8],
        tables: &HashMap<[u8; 4], (usize, usize)>,
        num_glyphs: usize,
    ) -> Vec<String> {
        if let Some(&(off, len)) = tables.get(b"post") {
            let pd = &data[off..off + len.min(data.len() - off)];
            if let Ok(fmt) = be_u32(pd, 0) {
                if fmt == 0x00010000 {
                    return (0..num_glyphs)
                        .map(|i| {
                            STANDARD_GLYPH_ORDER
                                .get(i)
                                .map(|s| s.to_string())
                                .unwrap_or_else(|| format!("glyph{i:05}"))
                        })
                        .collect();
                } else if fmt == 0x00020000 {
                    if let Ok(ng) = be_u16(pd, 32) {
                        let ng = (ng as usize).min(num_glyphs);
                        let mut names_idx = Vec::with_capacity(ng);
                        for i in 0..ng {
                            names_idx.push(be_u16(pd, 34 + 2 * i).unwrap_or(0) as usize);
                        }
                        let mut str_off = 34 + 2 * ng;
                        let mut custom = Vec::new();
                        while str_off < pd.len() {
                            let sl = pd[str_off] as usize;
                            str_off += 1;
                            if str_off + sl > pd.len() {
                                break;
                            }
                            custom.push(
                                String::from_utf8_lossy(&pd[str_off..str_off + sl]).into_owned(),
                            );
                            str_off += sl;
                        }
                        let mut out = Vec::with_capacity(num_glyphs);
                        for i in 0..num_glyphs {
                            if i < ng {
                                let idx = names_idx[i];
                                if idx < 258 {
                                    out.push(STANDARD_GLYPH_ORDER[idx].to_string());
                                } else if let Some(s) = custom.get(idx - 258) {
                                    out.push(s.clone());
                                } else {
                                    out.push(format!("glyph{i:05}"));
                                }
                            } else {
                                out.push(format!("glyph{i:05}"));
                            }
                        }
                        return out;
                    }
                }
            }
        }

        // Fallback like fontTools _getGlyphNamesFromCmap: glyphXXXXX + cmap names
        let mut order: Vec<String> = (0..num_glyphs)
            .map(|i| {
                if i == 0 {
                    ".notdef".to_string()
                } else {
                    format!("glyph{i:05}")
                }
            })
            .collect();
        let cmap = parse_cmap(data, tables.get(b"cmap").map(|&(o, l)| (o, l)));
        let mut reverse_min: HashMap<u16, u32> = HashMap::new();
        for (code, gid) in cmap {
            if (gid as usize) < num_glyphs {
                reverse_min
                    .entry(gid)
                    .and_modify(|c| *c = (*c).min(code))
                    .or_insert(code);
            }
        }
        let mut use_count: HashMap<String, usize> = HashMap::new();
        for (i, item) in order.iter_mut().enumerate() {
            if i == 0 {
                continue;
            }
            if let Some(&code) = reverse_min.get(&(i as u16)) {
                let base_name = agl_or_uni(code);
                let c = use_count.entry(base_name.clone()).or_insert(0);
                *c += 1;
                *item = if *c > 1 {
                    format!("{base_name}.alt{}", *c - 1)
                } else {
                    base_name
                };
            }
        }
        order
    }

    fn glyph_points(&self, gid: usize, depth: usize) -> anyhow::Result<(Vec<(f64, f64)>, Vec<usize>, Vec<u8>)> {
        if gid >= self.num_glyphs || depth > 32 {
            return Ok((Vec::new(), Vec::new(), Vec::new()));
        }
        let start = self.loca[gid];
        let end = self.loca[gid + 1];
        if start >= end {
            return Ok((Vec::new(), Vec::new(), Vec::new()));
        }
        let g = self
            .data
            .get(self.glyf_off + start..self.glyf_off + end)
            .ok_or_else(|| anyhow::anyhow!("glyph {gid} slice out of bounds"))?;
        let nc = be_i16(g, 0)?;
        if nc == 0 {
            return Ok((Vec::new(), Vec::new(), Vec::new()));
        }
        if nc > 0 {
            let nc = nc as usize;
            let mut end_pts = Vec::with_capacity(nc);
            for i in 0..nc {
                end_pts.push(be_u16(g, 10 + 2 * i)? as usize);
            }
            let num_points = *end_pts.last().unwrap_or(&0) + 1;
            let mut pos = 10 + 2 * nc;
            let ins_len = be_u16(g, pos)? as usize;
            pos += 2 + ins_len;
            let mut flags = Vec::with_capacity(num_points);
            while flags.len() < num_points && pos < g.len() {
                let f = g[pos];
                pos += 1;
                flags.push(f);
                if f & 0x08 != 0 && pos < g.len() {
                    let rep = g[pos] as usize;
                    pos += 1;
                    for _ in 0..rep {
                        if flags.len() < num_points {
                            flags.push(f);
                        }
                    }
                }
            }
            flags.resize(num_points, 0);

            let mut xs = Vec::with_capacity(num_points);
            let mut x: i32 = 0;
            for &f in &flags {
                if f & 0x02 != 0 {
                    let dx = *g.get(pos).ok_or_else(|| anyhow::anyhow!("x short eof"))? as i32;
                    pos += 1;
                    x += if f & 0x10 != 0 { dx } else { -dx };
                } else if f & 0x10 == 0 {
                    let dx = be_i16(g, pos)? as i32;
                    pos += 2;
                    x += dx;
                }
                xs.push(x as f64);
            }
            let mut ys = Vec::with_capacity(num_points);
            let mut y: i32 = 0;
            for &f in &flags {
                if f & 0x04 != 0 {
                    let dy = *g.get(pos).ok_or_else(|| anyhow::anyhow!("y short eof"))? as i32;
                    pos += 1;
                    y += if f & 0x20 != 0 { dy } else { -dy };
                } else if f & 0x20 == 0 {
                    let dy = be_i16(g, pos)? as i32;
                    pos += 2;
                    y += dy;
                }
                ys.push(y as f64);
            }
            let coords: Vec<(f64, f64)> = xs.into_iter().zip(ys).collect();
            return Ok((coords, end_pts, flags));
        }

        // Composite glyph
        let mut pos = 10usize;
        let mut all_c = Vec::<(f64, f64)>::new();
        let mut all_e = Vec::<usize>::new();
        let mut all_f = Vec::<u8>::new();
        loop {
            if pos + 4 > g.len() {
                break;
            }
            let cflags = be_u16(g, pos)?;
            let cgid = be_u16(g, pos + 2)? as usize;
            pos += 4;
            let (a1, a2) = if cflags & 0x0001 != 0 {
                let v = (be_i16(g, pos)? as i32, be_i16(g, pos + 2)? as i32);
                pos += 4;
                v
            } else {
                let v = (g[pos] as i8 as i32, g[pos + 1] as i8 as i32);
                pos += 2;
                v
            };
            let f2dot14 = |b: &[u8], o: usize| -> anyhow::Result<f64> {
                Ok(be_i16(b, o)? as f64 / 16384.0)
            };
            let mut t = (1.0, 0.0, 0.0, 1.0); // xx, xy, yx, yy
            if cflags & 0x0008 != 0 {
                let s = f2dot14(g, pos)?;
                pos += 2;
                t = (s, 0.0, 0.0, s);
            } else if cflags & 0x0040 != 0 {
                let sx = f2dot14(g, pos)?;
                let sy = f2dot14(g, pos + 2)?;
                pos += 4;
                t = (sx, 0.0, 0.0, sy);
            } else if cflags & 0x0080 != 0 {
                t = (
                    f2dot14(g, pos)?,
                    f2dot14(g, pos + 2)?,
                    f2dot14(g, pos + 4)?,
                    f2dot14(g, pos + 6)?,
                );
                pos += 8;
            }
            let (mut cc, ce, cf) = self.glyph_points(cgid, depth + 1)?;
            for p in &mut cc {
                let (nx, ny) = (p.0 * t.0 + p.1 * t.2, p.0 * t.1 + p.1 * t.3);
                *p = (nx, ny);
            }
            if cflags & 0x0002 != 0 {
                let mut dx = a1 as f64;
                let mut dy = a2 as f64;
                if cflags & 0x0800 != 0 || (cflags & 0x0400 == 0 && false) {
                    // SCALED_COMPONENT_OFFSET (Apple way)
                    let nx = dx * t.0 + dy * t.2;
                    let ny = dx * t.1 + dy * t.3;
                    dx = nx;
                    dy = ny;
                }
                for p in &mut cc {
                    p.0 += dx;
                    p.1 += dy;
                }
            }
            let base_pt = all_c.len();
            all_c.extend(cc);
            all_e.extend(ce.into_iter().map(|e| e + base_pt));
            all_f.extend(cf);
            if cflags & 0x0020 == 0 {
                break; // MORE_COMPONENTS not set
            }
        }
        Ok((all_c, all_e, all_f))
    }

    fn glyph_hash(&self, gid: usize) -> anyhow::Result<String> {
        let (coords, end_pts, flags) = self.glyph_points(gid, 0)?;
        if end_pts.is_empty() || coords.is_empty() {
            return Ok(String::new());
        }
        let mut pos_data = String::new();
        let mut last = 0usize;
        for &ep in &end_pts {
            for j in last..=ep.min(coords.len().saturating_sub(1)) {
                let (x, y) = coords[j];
                let flag = flags.get(j).copied().unwrap_or(0) & 0x01;
                pos_data.push_str(&fmt_coord(x));
                pos_data.push_str(&fmt_coord(y));
                pos_data.push_str(&flag.to_string());
            }
            last = ep + 1;
        }
        if pos_data.is_empty() {
            return Ok(String::new());
        }
        Ok(crate::cipher::md5_hex(&pos_data))
    }
}

fn fmt_coord(v: f64) -> String {
    if v.fract() == 0.0 && v.is_finite() {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

fn agl_or_uni(code: u32) -> String {
    if let Ok(idx) = UV2AGL.binary_search_by_key(&code, |&(k, _)| k) {
        return UV2AGL[idx].1.to_string();
    }
    if code <= 0xFFFF {
        format!("uni{code:04X}")
    } else {
        format!("u{code:X}")
    }
}

fn parse_cmap(data: &[u8], cmap_tbl: Option<(usize, usize)>) -> HashMap<u32, u16> {
    let mut out = HashMap::new();
    let Some((off, len)) = cmap_tbl else {
        return out;
    };
    let Some(cd) = data.get(off..off + len) else {
        return out;
    };
    let Ok(nt) = be_u16(cd, 2) else { return out };
    let mut best: Option<usize> = None;
    let mut best_score = -1i32;
    for i in 0..nt as usize {
        let rec = 4 + 8 * i;
        if rec + 8 > cd.len() {
            break;
        }
        let plat = be_u16(cd, rec).unwrap_or(0);
        let enc = be_u16(cd, rec + 2).unwrap_or(0);
        let sub = be_u32(cd, rec + 4).unwrap_or(0) as usize;
        let score = match (plat, enc) {
            (3, 10) | (0, 4..=6) => 5,
            (3, 1) | (0, _) => 4,
            _ => 0,
        };
        if score > best_score && sub < cd.len() {
            best_score = score;
            best = Some(sub);
        }
    }
    let Some(sub) = best else { return out };
    let fmt = be_u16(cd, sub).unwrap_or(0);
    if fmt == 4 {
        if let Ok(seg_x2) = be_u16(cd, sub + 6) {
            let seg = seg_x2 as usize / 2;
            let end_off = sub + 14;
            let start_off = end_off + 2 * seg + 2;
            let delta_off = start_off + 2 * seg;
            let ro_off = delta_off + 2 * seg;
            for i in 0..seg {
                let end_c = be_u16(cd, end_off + 2 * i).unwrap_or(0xFFFF) as u32;
                let start_c = be_u16(cd, start_off + 2 * i).unwrap_or(0) as u32;
                let delta = be_i16(cd, delta_off + 2 * i).unwrap_or(0) as i64;
                let ro = be_u16(cd, ro_off + 2 * i).unwrap_or(0) as usize;
                if start_c == 0xFFFF {
                    continue;
                }
                for c in start_c..=end_c.min(0xFFFE) {
                    let gid = if ro == 0 {
                        ((c as i64 + delta) & 0xFFFF) as u16
                    } else {
                        let addr = ro_off + 2 * i + ro + 2 * (c - start_c) as usize;
                        let g = be_u16(cd, addr).unwrap_or(0);
                        if g == 0 {
                            0
                        } else {
                            ((g as i64 + delta) & 0xFFFF) as u16
                        }
                    };
                    if gid != 0 {
                        out.entry(c).or_insert(gid);
                    }
                }
            }
        }
    } else if fmt == 12 {
        if let Ok(n_groups) = be_u32(cd, sub + 12) {
            for i in 0..n_groups.min(100_000) as usize {
                let g = sub + 16 + 12 * i;
                let sc = be_u32(cd, g).unwrap_or(0);
                let ec = be_u32(cd, g + 4).unwrap_or(0);
                let sg = be_u32(cd, g + 8).unwrap_or(0);
                for c in sc..=ec.min(sc + 0x10000) {
                    out.entry(c).or_insert((sg + (c - sc)) as u16);
                }
            }
        }
    }
    out
}

/// Port of `cxsecret_font.font2map`: returns `uni*` glyph name -> md5 hash map.
pub fn font2map(ttf_bytes: &[u8]) -> anyhow::Result<HashMap<String, String>> {
    let font = Ttf::parse(ttf_bytes)?;
    let mut map = HashMap::new();
    for (gid, name) in font.glyph_order.iter().enumerate().take(font.num_glyphs) {
        if name.starts_with("uni") {
            if let Ok(h) = font.glyph_hash(gid) {
                if !h.is_empty() {
                    map.insert(name.clone(), h);
                }
            }
        }
    }
    Ok(map)
}

pub fn decrypt_text(dst_fontmap: &HashMap<String, String>, encrypted_text: &str) -> String {
    let mut result = String::with_capacity(encrypted_text.len());
    for ch in encrypted_text.chars() {
        let char_code = format!("uni{:X}", ch as u32);
        let mut replaced = false;
        if let Some(dst_hash) = dst_fontmap.get(&char_code) {
            if let Some(orig_name) = HASH_TO_CHAR.get(dst_hash) {
                if orig_name.len() > 3 {
                    if let Ok(code) = u32::from_str_radix(&orig_name[3..], 16) {
                        if let Some(orig_char) = char::from_u32(code) {
                            result.push(orig_char);
                            replaced = true;
                        }
                    }
                }
            }
        }
        if !replaced {
            result.push(ch);
        }
    }
    result.chars().map(|c| KX_MAP.get(&c).copied().unwrap_or(c)).collect()
}

pub struct FontDecoder {
    font_map: HashMap<String, String>,
}

impl FontDecoder {
    pub fn from_html(html: &str) -> anyhow::Result<Self> {
        let style_re = Regex::new(r#"(?s)<style[^>]*id=["']cxSecretStyle["'][^>]*>(.*?)</style>"#)?;
        let b64_re = Regex::new(r"base64,([\w\W]+?)'")?;
        let cap = style_re
            .captures(html)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str())
            .ok_or_else(|| anyhow::anyhow!("未找到加密字体样式标签 cxSecretStyle"))?;
        let b64 = b64_re
            .captures(cap)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str())
            .ok_or_else(|| anyhow::anyhow!("无法从样式标签中提取字体数据"))?;
        // Python base64.b64decode is non-strict: discard non-alphabet characters
        let clean: String = b64
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '+' || *c == '/' || *c == '=')
            .collect();
        let bytes = STANDARD.decode(clean)?;
        Ok(Self {
            font_map: font2map(&bytes)?,
        })
    }

    pub fn decode(&self, text: &str) -> String {
        decrypt_text(&self.font_map, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vectors_synthetic_fonts() {
        // Self-contained synthetic TTFs (simple + composite outlines, post 2.0 & post 3.0).
        // Embedded via include_bytes! so tests never depend on host Windows fonts.
        let post2_bytes = include_bytes!("../tests/fixtures/fixture_post2.ttf");
        let post3_bytes = include_bytes!("../tests/fixtures/fixture_post3.ttf");

        let build_map = |bytes: &[u8]| {
            let f = Ttf::parse(bytes).unwrap();
            let mut m = HashMap::new();
            for (gid, name) in f.glyph_order.iter().enumerate() {
                m.insert(name.clone(), f.glyph_hash(gid).unwrap());
            }
            m
        };
        let post2_map = build_map(post2_bytes);
        let post3_map = build_map(post3_bytes);
        // Also verify the public font2map entry produces identical uni* hashes.
        let f2p2 = font2map(post2_bytes).unwrap();
        let f2p3 = font2map(post3_bytes).unwrap();

        let vectors: HashMap<String, String> = serde_json::from_str(include_str!(
            "../tests/fixtures/font_test_vectors.json"
        ))
        .unwrap();
        assert!(vectors.len() >= 100);
        for (k, expected_hash) in &vectors {
            let (file, name) = k.split_once(':').unwrap();
            let got = if file == "post2" {
                post2_map.get(name)
            } else {
                post3_map.get(name)
            };
            assert_eq!(got.map(|s| s.as_str()), Some(expected_hash.as_str()), "mismatch for {k}");
            let pub_got = if file == "post2" { f2p2.get(name) } else { f2p3.get(name) };
            assert_eq!(pub_got.map(|s| s.as_str()), Some(expected_hash.as_str()), "font2map mismatch for {k}");
        }
    }

    #[test]
    fn test_kangxi_and_decrypt_fallback() {
        let mut m = HashMap::new();
        m.insert("uni4E00".to_string(), "".to_string());
        assert_eq!(decrypt_text(&m, "⼀⼈abc"), "一人abc");
    }

    #[test]
    fn test_decrypt_against_real_font_map_table() {
        let raw: HashMap<String, String> =
            serde_json::from_str(include_str!("../resources/font_map_table.json")).unwrap();
        // Find the hash corresponding to Chinese character "一" (uni4E00) or any BMP hanzi entry
        let target_entry = raw.iter().find(|(k, _)| {
            k.strip_prefix("uni")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .and_then(char::from_u32)
                .map(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
                .unwrap_or(false)
        });
        let (target_name, target_hash) = target_entry.expect("hanzi entry exists in font_map_table.json");
        let expected_char = char::from_u32(u32::from_str_radix(&target_name[3..], 16).unwrap()).unwrap();
        // Simulate target font where encrypted codepoint U+E000 renders a glyph with that hash
        let mut dst = HashMap::new();
        dst.insert("uniE000".to_string(), target_hash.clone());
        assert_eq!(decrypt_text(&dst, "\u{E000}"), expected_char.to_string());
        assert_ne!(expected_char, '\u{E000}');
    }
}
