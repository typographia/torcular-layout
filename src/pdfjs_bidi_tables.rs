//! pdf.js 的遗留双向算法数据表（src/core/bidi.js, Mozilla, Apache-2.0）。
//! 仅在 `pdfjs-bidi` feature 下启用：作为与 pdf.js 文本提取对齐的兼容
//! 模式。默认路径使用 unicode_bidi 的现代 UAX#9。
//! 类表由 pdf.js 源码机械提取（baseTypes = U+0000-00FF；arabicTypes =
//! U+0600-06FF 按低字节索引，`None` = pdf.js 视为无效字符）。

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BidiType {
    Al,
    R,
    An,
    Para,
    Bn,
    Cs,
    En,
    Es,
    Et,
    L,
    Nsm,
    On,
    Sep,
    Ws,
}

use BidiType::*;

#[rustfmt::skip]
pub const BASE_TYPES: [BidiType; 256] = [
    BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Sep, BidiType::Para, BidiType::Sep, BidiType::Ws, BidiType::Para, BidiType::Bn, BidiType::Bn,
    BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Para, BidiType::Para, BidiType::Para, BidiType::Sep,
    BidiType::Ws, BidiType::On, BidiType::On, BidiType::Et, BidiType::Et, BidiType::Et, BidiType::On, BidiType::On, BidiType::On, BidiType::On, BidiType::On, BidiType::Es, BidiType::Cs, BidiType::Es, BidiType::Cs, BidiType::Cs,
    BidiType::En, BidiType::En, BidiType::En, BidiType::En, BidiType::En, BidiType::En, BidiType::En, BidiType::En, BidiType::En, BidiType::En, BidiType::Cs, BidiType::On, BidiType::On, BidiType::On, BidiType::On, BidiType::On,
    BidiType::On, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L,
    BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::On, BidiType::On, BidiType::On, BidiType::On, BidiType::On,
    BidiType::On, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L,
    BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::On, BidiType::On, BidiType::On, BidiType::On, BidiType::Bn,
    BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Para, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn,
    BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn, BidiType::Bn,
    BidiType::Cs, BidiType::On, BidiType::Et, BidiType::Et, BidiType::Et, BidiType::Et, BidiType::On, BidiType::On, BidiType::On, BidiType::On, BidiType::L, BidiType::On, BidiType::On, BidiType::Bn, BidiType::On, BidiType::On,
    BidiType::Et, BidiType::Et, BidiType::En, BidiType::En, BidiType::On, BidiType::L, BidiType::On, BidiType::On, BidiType::On, BidiType::En, BidiType::L, BidiType::On, BidiType::On, BidiType::On, BidiType::On, BidiType::On,
    BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L,
    BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::On, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L,
    BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L,
    BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::On, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L, BidiType::L,
];

#[rustfmt::skip]
pub const ARABIC_TYPES: [Option<BidiType>; 256] = [
    Some(BidiType::An), Some(BidiType::An), Some(BidiType::An), Some(BidiType::An), Some(BidiType::An), Some(BidiType::An), Some(BidiType::On), Some(BidiType::On), Some(BidiType::Al), Some(BidiType::Et), Some(BidiType::Et), Some(BidiType::Al), Some(BidiType::Cs), Some(BidiType::Al), Some(BidiType::On), Some(BidiType::On),
    Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Al), Some(BidiType::Al), None, Some(BidiType::Al), Some(BidiType::Al),
    Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al),
    Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al),
    Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm),
    Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm),
    Some(BidiType::An), Some(BidiType::An), Some(BidiType::An), Some(BidiType::An), Some(BidiType::An), Some(BidiType::An), Some(BidiType::An), Some(BidiType::An), Some(BidiType::An), Some(BidiType::An), Some(BidiType::Et), Some(BidiType::An), Some(BidiType::An), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al),
    Some(BidiType::Nsm), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al),
    Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al),
    Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al),
    Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al),
    Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al),
    Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al),
    Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::An), Some(BidiType::On), Some(BidiType::Nsm),
    Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::On), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Nsm), Some(BidiType::Al), Some(BidiType::Al),
    Some(BidiType::En), Some(BidiType::En), Some(BidiType::En), Some(BidiType::En), Some(BidiType::En), Some(BidiType::En), Some(BidiType::En), Some(BidiType::En), Some(BidiType::En), Some(BidiType::En), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al), Some(BidiType::Al),
];
