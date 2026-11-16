//! pdf.js 的遗留双向算法移植（src/core/bidi.js, Mozilla, Apache-2.0）。
//!
//! 仅在 `pdfjs-bidi` feature 下启用：作为与 pdf.js 文本提取逐位对齐的
//! 兼容模式（T1 文本 oracle）。默认路径使用 unicode_bidi 的现代 UAX#9。
//!
//! 实现的是 T.88/TR9 的一个 2011 年代子集（无 embedding、无 L1 行重置、
//! 无 L3/L4），与 pdf.js 的行为逐位一致——包括其旧版类表与 30% 检测。

use crate::pdfjs_bidi_tables::{BidiType, ARABIC_TYPES as arabic_types, BASE_TYPES as base_types};
use BidiType::*;

/// Whether pdf.js's `bidi(text, -1, vertical)` would choose the RTL
/// paragraph direction.  This is the same 30% / length-4 rule as `reorder`.
pub fn is_rtl(text: &str) -> bool {
    let mut num_bidi = 0usize;
    let mut length = 0usize;
    for ch in text.chars() {
        length += 1;
        let code = ch as u32;
        let class = if code <= 0x00ff {
            base_types[code as usize]
        } else if (0x0590..=0x05f4).contains(&code) {
            R
        } else if (0x0600..=0x06ff).contains(&code) {
            arabic_types[(code & 0xff) as usize].unwrap_or(L)
        } else if (0x0700..=0x08ac).contains(&code)
            || (0xfb50..=0xfdff).contains(&code)
            || (0xfe70..=0xfeff).contains(&code)
        {
            Al
        } else {
            L
        };
        if matches!(class, R | Al | An) {
            num_bidi += 1;
        }
    }
    if num_bidi == 0 {
        return false;
    }
    !((num_bidi as f64) / (length as f64) < 0.3 && length > 4)
}

/// pdf.js `bidi(str, -1, vertical)` 的文本部分：返回重排后的字符串。
pub fn reorder(text: &str) -> String {
    let mut chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return text.to_string();
    }

    // 类型指派（bidi.js 主体第一个循环）：0-00FF 查 baseTypes；
    // 0590-05F4 = R；0600-06FF 查 arabicTypes（无效字符 = L）；0700-08AC、
    // FB50-FDFF、FE70-FEFF = AL；其余 = L。
    let mut types = Vec::with_capacity(chars.len());
    let mut num_bidi = 0usize;
    for &ch in &chars {
        let code = ch as u32;
        let t = if code <= 0x00ff {
            base_types[code as usize]
        } else if (0x0590..=0x05f4).contains(&code) {
            R
        } else if (0x0600..=0x06ff).contains(&code) {
            arabic_types[(code & 0xff) as usize].unwrap_or(L)
        } else if (0x0700..=0x08ac).contains(&code)
            || (0xfb50..=0xfdff).contains(&code)
            || (0xfe70..=0xfeff).contains(&code)
        {
            Al
        } else {
            L
        };
        if matches!(t, R | Al | An) {
            num_bidi += 1;
        }
        types.push(t);
    }

    // bidi 方法检测：无 RTL 字符 = LTR；RTL 占比 < 30% 且长度 > 4 = LTR
    //（level 0）；否则 RTL（level 1）。
    if num_bidi == 0 {
        return text.to_string();
    }
    let start_level = if (num_bidi as f64) / (chars.len() as f64) < 0.3 && chars.len() > 4 {
        0usize
    } else {
        1usize
    };
    let mut levels = vec![start_level; chars.len()];

    // X1-X10 的替代：sor/eor 取决于起始层的奇偶。
    let e = if start_level % 2 == 1 { R } else { L };
    let sor = e;
    let eor = sor;

    // W1：NSM 继承前一字符的类型（行首继承 sor）。
    let mut last_type = sor;
    for t in &mut types {
        if *t == Nsm {
            *t = last_type;
        } else {
            last_type = *t;
        }
    }

    // W2：EN 的前向强类型为 AL 时改为 AN。
    last_type = sor;
    for t in &mut types {
        if *t == En {
            if last_type == Al {
                *t = An;
            }
        } else if matches!(*t, R | L | Al) {
            last_type = *t;
        }
    }

    // W3：AL 全部改为 R。
    for t in &mut types {
        if *t == Al {
            *t = R;
        }
    }

    // W4：两个 EN 之间的单个 ES 变 EN；两个同类数字之间的单个 CS 变该类。
    for i in 1..types.len().saturating_sub(1) {
        if types[i] == Es && types[i - 1] == En && types[i + 1] == En {
            types[i] = En;
        }
        if types[i] == Cs
            && (types[i - 1] == En || types[i - 1] == An)
            && types[i + 1] == types[i - 1]
        {
            types[i] = types[i - 1];
        }
    }

    // W5：EN 相邻的 ET 序列变 EN。
    for i in 0..types.len() {
        if types[i] == En {
            for j in (0..i).rev() {
                if types[j] != Et {
                    break;
                }
                types[j] = En;
            }
            for j in i + 1..types.len() {
                if types[j] != Et {
                    break;
                }
                types[j] = En;
            }
        }
    }

    // W6：其余分隔/终结符变 ON。
    for t in &mut types {
        if matches!(*t, Ws | Es | Et | Cs) {
            *t = On;
        }
    }

    // W7：EN 的前向强类型为 L 时变 L。
    last_type = sor;
    for t in &mut types {
        if *t == En {
            if last_type == L {
                *t = L;
            }
        } else if matches!(*t, R | L) {
            last_type = *t;
        }
    }

    // N1：ON 序列取两侧强类型（EN/AN 视作 R）；两侧不同则保持 ON。
    let mut i = 0usize;
    while i < types.len() {
        if types[i] == On {
            let end = find_unequal(&types, i + 1, On);
            let mut before = sor;
            for j in (0..i).rev() {
                if types[j] == L {
                    before = L;
                    break;
                }
                if matches!(types[j], R | En | An) {
                    before = R;
                    break;
                }
            }
            let mut after = eor;
            for &tt in types.iter().skip(end) {
                if tt == L {
                    after = L;
                    break;
                }
                if matches!(tt, R | En | An) {
                    after = R;
                    break;
                }
            }
            if before == after {
                for t in &mut types[i..end] {
                    *t = before;
                }
            }
            i = end - 1;
        }
        i += 1;
    }

    // N2：其余 ON 取嵌入方向。
    for t in &mut types {
        if *t == On {
            *t = e;
        }
    }

    // I1/I2：按层的奇偶提升级别。
    for (i, t) in types.iter().enumerate() {
        if levels[i] % 2 == 0 {
            if *t == R {
                levels[i] += 1;
            } else if matches!(*t, An | En) {
                levels[i] += 2;
            }
        } else if matches!(*t, L | An | En) {
            levels[i] += 1;
        }
    }

    // L2：从最高层到最低奇层，反转每段连续的该层以上序列。
    let mut highest = 0usize;
    let mut lowest_odd = 99usize;
    for &level in &levels {
        highest = highest.max(level);
        if level % 2 == 1 {
            lowest_odd = lowest_odd.min(level);
        }
    }
    let mut level = highest;
    while level >= lowest_odd {
        let mut start = None;
        for (i, &lv) in levels.iter().enumerate() {
            if lv < level {
                if let Some(s) = start.take() {
                    chars[s..i].reverse();
                }
            } else if start.is_none() {
                start = Some(i);
            }
        }
        if let Some(s) = start {
            chars[s..].reverse();
        }
        level -= 1;
        if level == 0 && lowest_odd == 0 {
            break;
        }
    }

    // pdf.js 尾部：'<' 和 '>' 从输出删除。
    chars.retain(|&ch| ch != '<' && ch != '>');
    chars.into_iter().collect()
}

fn find_unequal(types: &[BidiType], start: usize, value: BidiType) -> usize {
    for (j, t) in types.iter().enumerate().skip(start) {
        if *t != value {
            return j;
        }
    }
    types.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pure_ltr_passthrough() {
        assert_eq!(reorder("abc"), "abc");
        assert_eq!(reorder(""), "");
    }

    #[test]
    fn pure_rtl_reverses() {
        // 纯 RTL（>30%）→ level 1 → 整串反转。
        assert_eq!(reorder("םולש"), "שלום");
    }

    #[test]
    fn matches_the_node_reference_vectors() {
        // 期望值 = 原版 bidi.js 在 node 下的输出（tools/oracle/pdfjs-bidi.mjs）。
        assert_eq!(reorder("abc"), "abc");
        assert_eq!(reorder("םולש"), "שלום");
        assert_eq!(reorder("ا19"), "19ا");
        assert_eq!(reorder("㩈ِا⤶19"), "㩈ِا⤶19");
        assert_eq!(reorder("⤶اِ㩈 19"), "⤶ِا㩈 19");
    }

    #[test]
    fn arabic_digits_stay_ltr_within_rtl() {
        // AN 规则：RTL 文本中的阿拉伯数字串保持逻辑顺序（level +2）。
        // "ا19" 的重排 = "19ا"（数字不被反转）。
        assert_eq!(reorder("ا19"), "19ا");
    }
}
