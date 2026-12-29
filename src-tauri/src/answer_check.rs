use regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;

const CUT_CHARS: [&str; 19] = [
    "\n", ",", "，", "|", "\r", "\t", "#", "*", "-", "_", "+", "@", "~", "/", "\\", ".", "&", " ",
    "、",
];

const STRONG_DELIMITERS: [&str; 6] = ["\n", "|", "#", "\t", "\r", "、"];
const JUDGE_TRUE_WORDS: [&str; 9] = ["true", "t", "1", "对", "正确", "√", "是", "yes", "y"];
const JUDGE_FALSE_WORDS: [&str; 11] = [
    "false", "f", "0", "错", "错误", "×", "否", "no", "n", "不对", "不正确",
];

pub fn cut(answer: Option<&str>) -> Option<Vec<String>> {
    let s = answer?;
    for ch in CUT_CHARS {
        if !s.contains(ch) {
            continue;
        }
        let res: Vec<String> = s
            .split(ch)
            .map(|opt| opt.trim())
            .filter(|opt| !opt.is_empty())
            .map(|opt| opt.to_string())
            .collect();
        if !res.is_empty() {
            return Some(res);
        }
    }
    let stripped = s.trim();
    if stripped.is_empty() {
        None
    } else {
        Some(vec![stripped.to_string()])
    }
}

pub fn check_single(answer: &str) -> bool {
    let text = answer.trim();
    if text.is_empty() {
        return false;
    }
    for sep in STRONG_DELIMITERS {
        let count = text
            .split(sep)
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .count();
        if count > 1 {
            return false;
        }
    }
    true
}

pub fn check_multiple(answer: &str) -> bool {
    match cut(Some(answer)) {
        Some(list) => !list.is_empty(),
        None => false,
    }
}

pub fn check_completion(answer: &str) -> bool {
    !answer.is_empty()
}

pub fn check_judgement(
    answer: &str,
    true_list: &[String],
    false_list: &[String],
) -> i32 {
    let val = answer.trim().to_lowercase();
    if JUDGE_TRUE_WORDS.contains(&val.as_str())
        || true_list.iter().any(|x| x.to_lowercase() == val)
    {
        return 1;
    }
    if JUDGE_FALSE_WORDS.contains(&val.as_str())
        || false_list.iter().any(|x| x.to_lowercase() == val)
    {
        return 0;
    }
    -1
}

/// Validate an answer string for a question type.
/// `skip_validation` corresponds to `tiku.is_manual or tiku.skip_answer_validation`.
pub fn check_answer(
    answer: &str,
    q_type: &str,
    true_list: &[String],
    false_list: &[String],
    skip_validation: bool,
) -> bool {
    if skip_validation {
        return true;
    }
    match q_type {
        "single" => {
            check_single(answer) && check_judgement(answer, true_list, false_list) == -1
        }
        "multiple" => {
            check_multiple(answer) && check_judgement(answer, true_list, false_list) == -1
        }
        "completion" => check_completion(answer),
        "judgement" => check_judgement(answer, true_list, false_list) != -1,
        _ => true,
    }
}

static RE_CLEAN_RES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z]\s*[.、:：)?）]?\s*|[.,!?;:，。！？；：]").unwrap()
});
static RE_OPTION_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z]\s*[.、:：)?）]?\s*").unwrap());
static RE_WHITESPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
static RE_SIMILARITY_PUNCT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"[，。！？；：,.!?;:()（）\[\]【】"“”‘’\-_/\\|]"#).unwrap()
});
static RE_ANSWER_ALNUM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[A-Z0-9]+\z").unwrap());
static RE_ANSWER_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Z][.、:：)?）]").unwrap());
static RE_ANSWER_PUNCT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"[，。、！？；：,.!?;:()（）\[\]【】"“”‘’\-_/\\|]"#).unwrap()
});

fn clean_res_item(c: &str) -> String {
    // Python checks len(c) > 1 (Unicode code points), not UTF-8 byte length.
    let cleaned = if c.chars().count() > 1 {
        RE_CLEAN_RES.replace_all(c, "").into_owned()
    } else {
        c.to_string()
    };
    cleaned.trim().to_string()
}

pub fn clean_res(res: &[String]) -> Vec<String> {
    res.iter().map(|c| clean_res_item(c)).collect()
}

pub fn clean_res_str(res: &str) -> Vec<String> {
    vec![clean_res_item(res)]
}

pub fn is_subsequence(a: &str, o: &str) -> bool {
    let a_lower: Vec<char> = a.to_lowercase().chars().collect();
    let o_lower: Vec<char> = o.to_lowercase().chars().collect();
    let mut pos = 0usize;
    for c in a_lower {
        let mut found = false;
        while pos < o_lower.len() {
            let oc = o_lower[pos];
            pos += 1;
            if oc == c {
                found = true;
                break;
            }
        }
        if !found {
            return false;
        }
    }
    true
}

pub fn get_option_text(option: &str) -> String {
    RE_OPTION_PREFIX.replace(option, "").trim().to_string()
}

pub fn normalize_text(text: &str) -> String {
    let translated: String = text
        .chars()
        .map(|c| match c {
            '⻛' => '风',
            '⻔' => '门',
            '⻋' => '车',
            '⻢' => '马',
            other => other,
        })
        .collect();
    let no_prefix = RE_OPTION_PREFIX.replace(&translated, "");
    let no_ws = RE_WHITESPACE.replace_all(&no_prefix, "");
    let no_punct = RE_SIMILARITY_PUNCT.replace_all(&no_ws, "");
    no_punct.to_lowercase()
}

pub fn best_option_by_similarity(target: &str, options: &[String], threshold: f64) -> String {
    if target.is_empty() || options.is_empty() {
        return String::new();
    }
    let target_norm = normalize_text(target);
    if target_norm.is_empty() {
        return String::new();
    }

    let mut best_letter = String::new();
    let mut best_score = 0.0f64;
    for option in options {
        let option_text = get_option_text(option);
        let option_norm = normalize_text(&option_text);
        if option_norm.is_empty() {
            continue;
        }
        let score = sequence_matcher_ratio(&target_norm, &option_norm);
        if score > best_score {
            best_score = score;
            best_letter = option.chars().next().map(|c| c.to_string()).unwrap_or_default();
        }
    }

    if best_score >= threshold {
        log::info!(
            "相似度兜底匹配成功: {} (score={:.2}, threshold={:.2})",
            best_letter,
            best_score,
            threshold
        );
        best_letter
    } else {
        String::new()
    }
}

/// Port of Python `difflib.SequenceMatcher(None, a, b)` `.ratio()` with default `autojunk=True`.
/// Operates on Unicode code points (`char`) just like Python's sequence of `str` elements.
pub fn sequence_matcher_ratio(a: &str, b: &str) -> f64 {
    sequence_matcher_ratio_with(a, b, true)
}

pub fn sequence_matcher_ratio_with(a: &str, b: &str, autojunk: bool) -> f64 {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    let la = ac.len();
    let lb = bc.len();

    // `b2j` index for sequence b (`isjunk=None` -> empty junk set).
    let mut b2j: HashMap<char, Vec<usize>> = HashMap::new();
    for (i, &elt) in bc.iter().enumerate() {
        b2j.entry(elt).or_default().push(i);
    }

    // Purge popular elements (autojunk=True by default, kicks in when len(b) >= 200).
    if autojunk && lb >= 200 {
        let ntest = lb / 100 + 1;
        b2j.retain(|_, idxs| idxs.len() <= ntest);
    }

    let mut queue: Vec<(usize, usize, usize, usize)> = vec![(0, la, 0, lb)];
    let mut matching_blocks: Vec<(usize, usize, usize)> = Vec::new();

    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let (i, j, k) = find_longest_match(&ac, &bc, &b2j, alo, ahi, blo, bhi);
        if k > 0 {
            matching_blocks.push((i, j, k));
            if alo < i && blo < j {
                queue.push((alo, i, blo, j));
            }
            if i + k < ahi && j + k < bhi {
                queue.push((i + k, ahi, j + k, bhi));
            }
        }
    }

    matching_blocks.sort();

    // Collapse adjacent equal blocks, mirroring get_matching_blocks().
    let (mut i1, mut j1, mut k1) = (0usize, 0usize, 0usize);
    let mut non_adjacent: Vec<(usize, usize, usize)> = Vec::new();
    for (i2, j2, k2) in matching_blocks {
        if i1 + k1 == i2 && j1 + k1 == j2 {
            k1 += k2;
        } else {
            if k1 > 0 {
                non_adjacent.push((i1, j1, k1));
            }
            i1 = i2;
            j1 = j2;
            k1 = k2;
        }
    }
    if k1 > 0 {
        non_adjacent.push((i1, j1, k1));
    }

    let matches: usize = non_adjacent.iter().map(|t| t.2).sum();
    let total = la + lb;
    if total == 0 {
        1.0
    } else {
        2.0 * matches as f64 / total as f64
    }
}

fn find_longest_match(
    a: &[char],
    b: &[char],
    b2j: &HashMap<char, Vec<usize>>,
    alo: usize,
    ahi: usize,
    blo: usize,
    bhi: usize,
) -> (usize, usize, usize) {
    let mut besti = alo;
    let mut bestj = blo;
    let mut bestsize = 0usize;

    let mut j2len: HashMap<usize, usize> = HashMap::new();
    for i in alo..ahi {
        let mut newj2len: HashMap<usize, usize> = HashMap::new();
        if let Some(js) = b2j.get(&a[i]) {
            for &j in js {
                if j < blo {
                    continue;
                }
                if j >= bhi {
                    break;
                }
                let prev = if j > 0 {
                    j2len.get(&(j - 1)).copied().unwrap_or(0)
                } else {
                    0
                };
                let k = prev + 1;
                newj2len.insert(j, k);
                if k > bestsize {
                    besti = i + 1 - k;
                    bestj = j + 1 - k;
                    bestsize = k;
                }
            }
        }
        j2len = newj2len;
    }

    // Extend the best by non-junk elements on each end (all chars are non-junk here;
    // this also bridges "popular" characters removed from `b2j` by autojunk).
    while besti > alo && bestj > blo && a[besti - 1] == b[bestj - 1] {
        besti -= 1;
        bestj -= 1;
        bestsize += 1;
    }
    while besti + bestsize < ahi
        && bestj + bestsize < bhi
        && a[besti + bestsize] == b[bestj + bestsize]
    {
        bestsize += 1;
    }

    (besti, bestj, bestsize)
}

/// Port of `api/base.py` `normalize_answer_text` used when comparing submitted vs correct answers.
pub fn normalize_answer_text(ans: &str) -> String {
    let no_ws = RE_WHITESPACE.replace_all(ans, "");
    let s = no_ws.to_uppercase();
    const TRUE_SET: [&str; 9] = ["TRUE", "T", "1", "对", "正确", "√", "是", "YES", "Y"];
    const FALSE_WORDS: [&str; 12] = [
        "FALSE", "F", "0", "错", "错误", "×", "X", "否", "NO", "N", "不对", "不正确",
    ];
    if TRUE_SET.contains(&s.as_str()) {
        return "TRUE".to_string();
    }
    if FALSE_WORDS.contains(&s.as_str()) {
        return "FALSE".to_string();
    }
    if RE_ANSWER_ALNUM.is_match(&s) {
        return s;
    }
    let no_prefix = RE_ANSWER_PREFIX.replace(&s, "");
    RE_ANSWER_PUNCT.replace_all(&no_prefix, "").into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svec(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn test_cut_priority_and_edges() {
        assert_eq!(cut(None), None);
        assert_eq!(cut(Some("")), None);
        assert_eq!(cut(Some("   ")), None);
        assert_eq!(
            cut(Some("A, B\nC")),
            Some(svec(&["A, B", "C"]))
        );
        assert_eq!(cut(Some("A\nB,C")), Some(svec(&["A", "B,C"])));
        // Only highest-priority present delimiter used; empties dropped.
        assert_eq!(cut(Some(" A , B ")), Some(svec(&["A", "B"])));
        // Delimiters all yielding empty parts fall back to whole stripped string.
        assert_eq!(cut(Some(",,")), Some(svec(&[",,"])));
        assert_eq!(cut(Some("  single  ")), Some(svec(&["single"])));
        // Space has higher priority than 、 in cut_char.
        assert_eq!(
            cut(Some(" 苹果 、 香蕉 ")),
            Some(svec(&["苹果", "、", "香蕉"]))
        );
    }

    #[test]
    fn test_check_judgement() {
        let tl = svec(&["Yep"]);
        let fl = svec(&["Nope"]);
        assert_eq!(check_judgement(" true ", &tl, &fl), 1);
        assert_eq!(check_judgement("Y", &tl, &fl), 1);
        assert_eq!(check_judgement("正确", &tl, &fl), 1);
        assert_eq!(check_judgement("yep", &tl, &fl), 1);
        assert_eq!(check_judgement("FALSE", &tl, &fl), 0);
        assert_eq!(check_judgement("不对", &tl, &fl), 0);
        assert_eq!(check_judgement("nope", &tl, &fl), 0);
        assert_eq!(check_judgement("×", &tl, &fl), 0);
        assert_eq!(check_judgement("x", &tl, &fl), -1);
        assert_eq!(check_judgement("maybe", &tl, &fl), -1);
    }

    #[test]
    fn test_check_answer_types_and_exemptions() {
        let empty: Vec<String> = vec![];
        assert!(check_answer("", "single", &empty, &empty, true));
        assert!(check_answer("A\nB", "single", &empty, &empty, true));

        assert!(check_answer("A", "single", &empty, &empty, false));
        assert!(check_answer("苹果，香蕉", "single", &empty, &empty, false));
        assert!(check_answer("A|", "single", &empty, &empty, false));
        assert!(!check_answer("A\nB", "single", &empty, &empty, false));
        assert!(!check_answer("A、B", "single", &empty, &empty, false));
        assert!(!check_answer("正确", "single", &empty, &empty, false));
        assert!(!check_answer("", "single", &empty, &empty, false));

        assert!(check_answer("AB", "multiple", &empty, &empty, false));
        assert!(check_answer("A", "multiple", &empty, &empty, false));
        assert!(!check_answer("对", "multiple", &empty, &empty, false));
        assert!(!check_answer("", "multiple", &empty, &empty, false));

        assert!(check_answer("答案", "completion", &empty, &empty, false));
        assert!(check_answer(" ", "completion", &empty, &empty, false));
        assert!(!check_answer("", "completion", &empty, &empty, false));

        assert!(check_answer("错", "judgement", &empty, &empty, false));
        assert!(!check_answer("x", "judgement", &empty, &empty, false));

        assert!(check_answer("", "shortanswer", &empty, &empty, false));
        assert!(check_answer("", "unknown", &empty, &empty, false));
    }

    #[test]
    fn test_clean_res_and_subsequence() {
        assert_eq!(clean_res(&svec(&["A. 苹果，香蕉"])), svec(&["苹果香蕉"]));
        assert_eq!(clean_res(&svec(&["B", "中"])), svec(&["B", "中"]));
        assert_eq!(clean_res(&svec(&["AB"])), svec(&["B"]));
        // Leading spaces prevent anchored letter prefix from matching; punctuation still removed.
        assert_eq!(clean_res_str("  C: 橙子！ "), vec!["C 橙子".to_string()]);

        assert!(is_subsequence("abc", "A1B2C"));
        assert!(!is_subsequence("ca", "abc"));
        assert!(is_subsequence("", "anything"));
        assert!(is_subsequence("", ""));
    }

    #[test]
    fn test_sequence_matcher_ratio_python_vectors() {
        let close = |x: f64, y: f64| (x - y).abs() < 1e-12;
        assert!(close(sequence_matcher_ratio("", ""), 1.0));
        assert!(close(sequence_matcher_ratio("abcd", "bcde"), 0.75));
        assert!(close(sequence_matcher_ratio("ab", "ba"), 0.5));
        assert!(close(
            sequence_matcher_ratio("abxcd", "abcd"),
            0.8888888888888888
        ));
        assert!(close(
            sequence_matcher_ratio(" abcd", "abcd abcd"),
            0.7142857142857143
        ));
        assert!(close(
            sequence_matcher_ratio("北京市海淀区的天气真好", "北京市朝阳区的天气很好"),
            0.7272727272727273
        ));
        assert!(close(sequence_matcher_ratio("⻛⻔⻋⻢", "风门车马"), 0.0));

        // Autojunk=True cases computed with Python difflib.SequenceMatcher.
        let a1 = format!("x{}{}", "a".repeat(200), "y".repeat(50));
        let b1 = format!("x{}{}{}{}", "b".repeat(100), "a".repeat(100), "y".repeat(50), "");
        assert_eq!(b1.len(), 251);
        assert!(close(sequence_matcher_ratio(&a1, &b1), 0.00398406374501992));
        assert!(close(
            sequence_matcher_ratio_with(&a1, &b1, false),
            0.601593625498008
        ));

        let a2: String = (0..220).map(|i| char::from(b'a' + (i % 5) as u8)).collect();
        let b2: String = (0..210).map(|i| char::from(b'a' + ((i * 3) % 5) as u8)).collect();
        assert!(close(sequence_matcher_ratio(&a2, &b2), 0.004651162790697674));
        assert!(close(
            sequence_matcher_ratio_with(&a2, &b2, false),
            0.4930232558139535
        ));
    }

    #[test]
    fn test_best_option_by_similarity_and_normalize() {
        assert_eq!(get_option_text("A. 你好"), "你好");
        assert_eq!(normalize_text("A. ⻛⻔⻋⻢ ！、"), "风门车马、");

        let options = svec(&["A. 香蕉", "B. 苹果", "C. 橙子"]);
        assert_eq!(best_option_by_similarity("B. 苹果", &options, 0.8), "B");
        assert_eq!(best_option_by_similarity("苹果", &options, 0.8), "B");
        // Tie keeps the first option.
        let tied = svec(&["A. 苹果", "B. 苹果"]);
        assert_eq!(best_option_by_similarity("苹果", &tied, 0.8), "A");
        assert_eq!(best_option_by_similarity("", &options, 0.8), "");
        assert_eq!(best_option_by_similarity("苹果", &[], 0.8), "");
        assert_eq!(
            best_option_by_similarity("完全不相关的字符串xyz", &options, 0.8),
            ""
        );
    }

    #[test]
    fn test_normalize_answer_text() {
        assert_eq!(normalize_answer_text("A、B"), "B");
        assert_eq!(normalize_answer_text("AC"), "AC");
        assert_eq!(normalize_answer_text("A. 苹果"), "苹果");
        assert_eq!(normalize_answer_text("B：苹果。"), "苹果");
        assert_eq!(normalize_answer_text("true"), "TRUE");
        assert_eq!(normalize_answer_text("对"), "TRUE");
        assert_eq!(normalize_answer_text("x"), "FALSE");
        assert_eq!(normalize_answer_text("  a b  "), "AB");
        assert_eq!(normalize_answer_text("1."), "1");
        assert_eq!(normalize_answer_text("A B C"), "ABC");
        assert_eq!(normalize_answer_text(""), "");
    }
}
