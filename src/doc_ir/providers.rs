use super::*;

/// A pluggable translation source.  The engine never talks to an LLM
/// directly: the CLI wires a provider (the deterministic perturbation
/// simulator first, an external service later).
pub trait TranslationProvider {
    fn translate(&mut self, paragraph_id: u32, text: &str) -> String;
}

/// Deterministic pseudo-translation: shuffles word order and expands the
/// length by a seeded random percentage, simulating the target-language
/// expansion the typesetter must absorb.  Placeholders are the caller's
/// responsibility (they never reach the provider).
pub struct PerturbationProvider {
    seed: u64,
    state: u64,
    min_expansion_pct: u32,
    max_expansion_pct: u32,
    pub translations: usize,
}

impl PerturbationProvider {
    /// `seed` makes the whole run reproducible; expansion bounds are
    /// inclusive percentages (e.g. 15..=60 emulates EN→DE growth).
    pub fn new(seed: u64, min_expansion_pct: u32, max_expansion_pct: u32) -> Self {
        Self {
            seed: seed.max(1),
            state: seed.max(1),
            min_expansion_pct: min_expansion_pct.min(max_expansion_pct),
            max_expansion_pct: max_expansion_pct.max(min_expansion_pct),
            translations: 0,
        }
    }

    fn next_u64(&mut self) -> u64 {
        // xorshift64*; deterministic and dependency-free.
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }

    fn expansion_pct(&mut self) -> u32 {
        let span = self.max_expansion_pct - self.min_expansion_pct;
        if span == 0 {
            return self.min_expansion_pct;
        }
        self.min_expansion_pct + (self.next_u64() % u64::from(span + 1)) as u32
    }
}

/// A readable mock translation service: a small built-in English→中文
/// dictionary covers common words; unknown words pass through in their
/// original form so the output stays visually comparable to the source
/// (layout QA mock — no network, deterministic).
pub struct MockZhProvider {
    pub translations: usize,
}

impl Default for MockZhProvider {
    fn default() -> Self {
        Self { translations: 0 }
    }
}

/// Common English → 中文 (layout-density representative; NOT a real MT).
const MOCK_ZH_DICT: &[(&str, &str)] = &[
    ("the", "该"),
    ("a", "一个"),
    ("an", "一个"),
    ("and", "和"),
    ("or", "或"),
    ("of", "的"),
    ("in", "在"),
    ("on", "在"),
    ("to", "到"),
    ("for", "为"),
    ("with", "带有"),
    ("by", "通过"),
    ("at", "于"),
    ("from", "来自"),
    ("is", "是"),
    ("are", "是"),
    ("was", "曾是"),
    ("were", "曾是"),
    ("be", "成为"),
    ("been", "已被"),
    ("being", "正被"),
    ("this", "这"),
    ("that", "那"),
    ("these", "这些"),
    ("those", "那些"),
    ("we", "我们"),
    ("our", "我们的"),
    ("us", "我们"),
    ("you", "你们"),
    ("they", "他们"),
    ("their", "他们的"),
    ("them", "他们"),
    ("it", "它"),
    ("its", "它的"),
    ("he", "他"),
    ("she", "她"),
    ("can", "能够"),
    ("could", "可以"),
    ("may", "可能"),
    ("might", "或许"),
    ("will", "将"),
    ("would", "将会"),
    ("shall", "须"),
    ("should", "应"),
    ("must", "必须"),
    ("not", "不"),
    ("no", "无"),
    ("yes", "是"),
    ("all", "全部"),
    ("any", "任何"),
    ("some", "某些"),
    ("each", "每"),
    ("more", "更多"),
    ("most", "最"),
    ("less", "更少"),
    ("few", "少"),
    ("new", "新"),
    ("old", "旧"),
    ("first", "第一"),
    ("last", "最后"),
    ("next", "下一个"),
    ("other", "其他"),
    ("same", "相同"),
    ("use", "使用"),
    ("used", "已用"),
    ("using", "使用中"),
    ("model", "模型"),
    ("models", "模型"),
    ("data", "数据"),
    ("method", "方法"),
    ("methods", "方法"),
    ("result", "结果"),
    ("results", "结果"),
    ("study", "研究"),
    ("paper", "本文"),
    ("work", "工作"),
    ("approach", "方法"),
    ("problem", "问题"),
    ("task", "任务"),
    ("system", "系统"),
    ("language", "语言"),
    ("text", "文本"),
    ("image", "图像"),
    ("table", "表格"),
    ("figure", "图"),
    ("section", "节"),
    ("chapter", "章"),
    ("page", "页"),
    ("example", "例"),
    ("case", "情形"),
    ("time", "时间"),
    ("year", "年"),
    ("years", "年"),
    ("number", "数"),
    ("value", "值"),
    ("values", "值"),
    ("high", "高"),
    ("low", "低"),
    ("large", "大"),
    ("small", "小"),
    ("good", "好"),
    ("best", "最佳"),
    ("better", "更好"),
    ("based", "基于"),
    ("such", "此类"),
    ("than", "比"),
    ("also", "也"),
    ("but", "但"),
    ("however", "然而"),
    ("therefore", "因此"),
    ("thus", "由此"),
    ("when", "当"),
    ("where", "其中"),
    ("which", "其"),
    ("who", "谁"),
    ("what", "什么"),
    ("how", "如何"),
    ("why", "为何"),
    ("because", "因为"),
    ("between", "之间"),
    ("during", "期间"),
    ("after", "之后"),
    ("before", "之前"),
    ("over", "超过"),
    ("under", "低于"),
    ("into", "进入"),
    ("onto", "到"),
    ("about", "关于"),
    ("propose", "提出"),
    ("proposed", "提出了"),
    ("show", "表明"),
    ("shows", "表明"),
    ("shown", "已表明"),
    ("provide", "提供"),
    ("gives", "给出"),
    ("given", "给定"),
    ("find", "发现"),
    ("found", "发现"),
    ("make", "使得"),
    ("makes", "使得"),
    ("made", "作出了"),
    ("include", "包括"),
    ("includes", "包括"),
    ("including", "包括"),
    ("following", "如下"),
    ("above", "上述"),
    ("below", "下面"),
    ("both", "两者"),
    ("only", "仅"),
    ("very", "很"),
    ("as", "如同"),
    ("so", "因此"),
    ("if", "若"),
    ("then", "则"),
    ("one", "一"),
    ("two", "二"),
    ("three", "三"),
    ("text.", "文本。"),
    ("model.", "模型。"),
    ("results.", "结果。"),
];

impl MockZhProvider {
    fn lookup(&self, token: &str) -> Option<&'static str> {
        let bare = token.trim_matches(|ch: char| {
            ch.is_ascii_punctuation() || ch == '“' || ch == '”' || ch == '‘' || ch == '’'
        });
        let lower = bare.to_ascii_lowercase();
        MOCK_ZH_DICT
            .iter()
            .find(|(en, _)| *en == lower.as_str() || *en == bare)
            .map(|(_, zh)| *zh)
    }

    /// Splits off leading/trailing ASCII punctuation and keeps it around the
    /// replacement, so 「引用[1]」-style fragments keep their brackets.
    fn translate_token(&self, token: &str) -> String {
        let mut prefix = String::new();
        let mut suffix = String::new();
        let mut core = token;
        while let Some(first) = core.chars().next() {
            if first.is_ascii_punctuation() {
                prefix.push(first);
                core = &core[first.len_utf8()..];
            } else {
                break;
            }
        }
        while let Some(last) = core.chars().last() {
            if last.is_ascii_punctuation() {
                suffix.insert(0, last);
                core = &core[..core.len() - last.len_utf8()];
            } else {
                break;
            }
        }
        match self.lookup(core) {
            Some(zh) => {
                // Final sentence punctuation becomes a full stop when the
                // whole token ends a sentence.
                let suffix = if suffix == "." {
                    "。"
                } else {
                    suffix.as_str()
                };
                format!("{prefix}{zh}{suffix}")
            }
            None => {
                // Numbers and formulas pass through (content, not prose —
                // the leak probe compares word prefixes, digits are inert);
                // every other unknown word becomes deterministic pseudo-Han
                // from a common-character pool, so the output never carries
                // the source verbatim and the density stays realistic.
                if core
                    .chars()
                    .all(|ch| ch.is_ascii_digit() || ch.is_ascii_punctuation())
                {
                    return token.to_string();
                }
                format!("{prefix}{}{suffix}", pseudo_han(core))
            }
        }
    }
}

/// Deterministic pseudo-Han for an unknown word: FNV-1a over the bytes
/// picks characters from a pool of frequent hanzi; length tracks the
/// source word (1 char per ≤4 source chars, clamped 1..=4) so line
/// lengths behave like real CJK translations.
fn pseudo_han(word: &str) -> String {
    const POOL: &str = "的一是了我有不人他这中们时大地为子中你得说么上以也下就要人生出于而在于有你我他她们各自东西南北中大小多少上下左右前后里外好坏新旧的";
    let mut hash = 0xcbf29ce484222325u64;
    for byte in word.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let chars: Vec<char> = POOL.chars().collect();
    let target_len = ((word.chars().count() + 3) / 4).clamp(1, 4);
    let mut out = String::with_capacity(target_len * 3);
    let mut state = hash;
    for _ in 0..target_len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.push(chars[(state % chars.len() as u64) as usize]);
    }
    out
}

impl TranslationProvider for MockZhProvider {
    fn translate(&mut self, _paragraph_id: u32, text: &str) -> String {
        self.translations += 1;
        // Word-for-word through the dictionary; unknown words pass through
        // (mixed EN/中文 output is expected — it makes coverage visible).
        let mut out = String::with_capacity(text.len() * 3);
        for token in text.split(' ') {
            if token.is_empty() {
                continue;
            }
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&self.translate_token(token));
        }
        // Newlines survive (multi-line paragraphs keep their shape).
        out
    }
}

/// The layout-QA mock: every character shifts +1 within its own encoding
/// family — ASCII inside ASCII (0x7F saturates), non-ASCII inside Unicode
/// (char::MAX saturates).  The output has exactly the source's character
/// count, spacing and punctuation classes, so any layout difference
/// between source and translated pages is the pipeline's doing, never the
/// mock's (word lengths identical → wrap points comparable one-to-one).
pub struct ShiftMockProvider {
    pub translations: usize,
}

impl Default for ShiftMockProvider {
    fn default() -> Self {
        Self { translations: 0 }
    }
}

impl ShiftMockProvider {
    fn shift_char(ch: char) -> char {
        // Whitespace stays whitespace: the mock is a layout instrument, and
        // the line-wrap structure it exists to check is built on whitespace.
        // Shifting 0x20→0x21 turned every paragraph into one unbreakable
        // token and the CLCE dual run rendered whole paragraphs as 500-pt
        // single lines.  Every visible character still traces back by -1.
        if ch.is_whitespace() {
            return ch;
        }
        if ch.is_ascii() {
            if (ch as u32) < 0x7F {
                char::from_u32(ch as u32 + 1).unwrap_or(ch)
            } else {
                ch // 0x7F saturates
            }
        } else if (ch as u32) < char::MAX as u32 {
            char::from_u32(ch as u32 + 1).unwrap_or(ch)
        } else {
            ch // char::MAX saturates
        }
    }
}

/// Splits text into structured-markup tokens (`<style>`, `</code>`, …)
/// and prose runs: the provider-facing structured input carries tags that
/// must reach the engine verbatim, so the mocks shift only the prose.
fn split_markup_runs(text: &str) -> Vec<(bool /*is_tag*/, &str)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if let Some(end) = text[i..].find('>').map(|offset| i + offset) {
                let inner = &text[i + 1..end];
                let name: String = inner
                    .chars()
                    .skip_while(|ch| *ch == '/')
                    .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                    .collect();
                let is_tag = !name.is_empty()
                    && inner
                        .chars()
                        .all(|ch| ch == '/' || ch.is_ascii_alphanumeric() || ch == '_');
                if is_tag {
                    if start < i {
                        out.push((false, &text[start..i]));
                    }
                    out.push((true, &text[i..=end]));
                    i = end + 1;
                    start = i;
                    continue;
                }
            }
        }
        i += 1;
    }
    if start < text.len() {
        out.push((false, &text[start..]));
    }
    out
}

impl TranslationProvider for ShiftMockProvider {
    fn translate(&mut self, _paragraph_id: u32, text: &str) -> String {
        self.translations += 1;
        let mut out = String::with_capacity(text.len());
        for (is_tag, run) in split_markup_runs(text) {
            if is_tag {
                out.push_str(run);
            } else {
                out.extend(run.chars().map(Self::shift_char));
            }
        }
        out
    }
}

impl TranslationProvider for PerturbationProvider {
    fn translate(&mut self, paragraph_id: u32, text: &str) -> String {
        self.translations += 1;
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.is_empty() {
            return String::new();
        }
        // Seed the stream from (seed, paragraph id) only, so output is
        // stable regardless of provider call order.
        self.state = self
            .seed
            .wrapping_mul(0x9E3779B97F4A7C15)
            .wrapping_add(u64::from(paragraph_id).wrapping_mul(0x636413622384679))
            .wrapping_add(0x2545F4914F6CDD1D)
            .max(1);

        let pct = self.expansion_pct();
        let source_chars: Vec<char> = text.chars().collect();
        let target_len =
            ((source_chars.len() as u64 * (100 + u64::from(pct))) / 100).max(1) as usize;

        // Fisher-Yates over words with the seeded stream, then grow by
        // cycling the shuffled words with random case flips for ASCII.
        let mut rng_words = words.clone();
        for i in (1..rng_words.len()).rev() {
            let j = (self.next_u64() % u64::from(i as u64 + 1)) as usize;
            rng_words.swap(i, j);
        }
        let mut out = String::with_capacity(target_len * 4);
        let mut cursor = 0usize;
        while out.chars().count() < target_len {
            let word = rng_words[cursor % rng_words.len()];
            let flipped: String = word
                .chars()
                .map(|ch| {
                    if ch.is_ascii_alphabetic() && self.next_u64() % 4 == 0 {
                        if ch.is_lowercase() {
                            ch.to_ascii_uppercase()
                        } else {
                            ch.to_ascii_lowercase()
                        }
                    } else {
                        ch
                    }
                })
                .collect();
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&flipped);
            cursor += 1;
            if cursor > target_len * 2 {
                break; // defensive: never loop forever on pathological input
            }
        }
        out
    }
}
