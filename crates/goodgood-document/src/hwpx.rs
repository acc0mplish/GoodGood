//! The HWPX encoder.
//!
//! Writes the seven parts the reference serializer saves: the uncompressed
//! `mimetype` first, the package description files, `header.xml` with the
//! fonts, borders and paragraph shapes, and `section0.xml` with the text and
//! tables. The package declares `xmlVersion` 1.5, the version Hangul 13
//! writes, so the lengths below are read with that version's rules.

use std::fmt::Write as _;
use std::io::{Cursor, Write as _};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use crate::text::{columns, xml};
use crate::{
    Accent, Align, Block, Document, Error, Font, ParagraphKind, Record, RecordItem, Sheet, Text,
};

/// Tokens shared with the HTML report stylesheet.
const COLOR_TEXT: &str = "#1b1f24";
const COLOR_TABLE_BORDER: &str = "#c9ced6";
const COLOR_TABLE_HEADER: &str = "#f1f3f6";
const COLOR_NOTICE_BG: &str = "#fff8e5";
const COLOR_NOTICE_BAR: &str = "#9a6700";
const COLOR_ACCENT_GOOD: &str = "#1a7f37";
const COLOR_ACCENT_VULNERABLE: &str = "#b42318";
const COLOR_ACCENT_MANUAL: &str = "#9a6700";
const COLOR_ACCENT_NOT_APPLICABLE: &str = "#8c959f";
const COLOR_ACCENT_UNREADABLE: &str = "#57606a";

/// The XML namespaces every part declares, as Hancom Office Hangul writes them.
const NAMESPACES: &str = concat!(
    r##"xmlns:ha="http://www.hancom.co.kr/hwpml/2011/app" "##,
    r##"xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph" "##,
    r##"xmlns:hp10="http://www.hancom.co.kr/hwpml/2016/paragraph" "##,
    r##"xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" "##,
    r##"xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core" "##,
    r##"xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head" "##,
    r##"xmlns:hhs="http://www.hancom.co.kr/hwpml/2011/history" "##,
    r##"xmlns:hm="http://www.hancom.co.kr/hwpml/2011/master-page" "##,
    r##"xmlns:hpf="http://www.hancom.co.kr/schema/2011/hpf" "##,
    r##"xmlns:dc="http://purl.org/dc/elements/1.1/" "##,
    r##"xmlns:opf="http://www.idpf.org/2007/opf/" "##,
    r##"xmlns:ooxmlchart="http://www.hancom.co.kr/hwpml/2016/ooxmlchart" "##,
    r##"xmlns:hwpunitchar="http://www.hancom.co.kr/hwpml/2016/HwpUnitChar" "##,
    r##"xmlns:epub="http://www.idpf.org/2007/ops" "##,
    r##"xmlns:config="urn:oasis:names:tc:opendocument:xmlns:config:1.0""##,
);

/// The numbering levels a document header declares, as Hancom Office does.
const NUMBERINGS: &str = concat!(
    r##"<hh:numberings itemCnt="1"><hh:numbering id="1" start="0">"##,
    r##"<hh:paraHead start="1" level="1" align="LEFT" useInstWidth="1" autoIndent="1" widthAdjust="0" textOffsetType="PERCENT" textOffset="50" numFormat="DIGIT" charPrIDRef="4294967295" checkable="0">^1.</hh:paraHead>"##,
    r##"<hh:paraHead start="1" level="2" align="LEFT" useInstWidth="1" autoIndent="1" widthAdjust="0" textOffsetType="PERCENT" textOffset="50" numFormat="HANGUL_SYLLABLE" charPrIDRef="4294967295" checkable="0">^2.</hh:paraHead>"##,
    r##"<hh:paraHead start="1" level="3" align="LEFT" useInstWidth="1" autoIndent="1" widthAdjust="0" textOffsetType="PERCENT" textOffset="50" numFormat="DIGIT" charPrIDRef="4294967295" checkable="0">^3)</hh:paraHead>"##,
    r##"<hh:paraHead start="1" level="4" align="LEFT" useInstWidth="1" autoIndent="1" widthAdjust="0" textOffsetType="PERCENT" textOffset="50" numFormat="HANGUL_SYLLABLE" charPrIDRef="4294967295" checkable="0">^4)</hh:paraHead>"##,
    r##"<hh:paraHead start="1" level="5" align="LEFT" useInstWidth="1" autoIndent="1" widthAdjust="0" textOffsetType="PERCENT" textOffset="50" numFormat="DIGIT" charPrIDRef="4294967295" checkable="0">(^5)</hh:paraHead>"##,
    r##"<hh:paraHead start="1" level="6" align="LEFT" useInstWidth="1" autoIndent="1" widthAdjust="0" textOffsetType="PERCENT" textOffset="50" numFormat="HANGUL_SYLLABLE" charPrIDRef="4294967295" checkable="0">(^6)</hh:paraHead>"##,
    r##"<hh:paraHead start="1" level="7" align="LEFT" useInstWidth="1" autoIndent="1" widthAdjust="0" textOffsetType="PERCENT" textOffset="50" numFormat="CIRCLED_DIGIT" charPrIDRef="4294967295" checkable="1">^7</hh:paraHead>"##,
    r##"<hh:paraHead start="1" level="8" align="LEFT" useInstWidth="1" autoIndent="1" widthAdjust="0" textOffsetType="PERCENT" textOffset="50" numFormat="CIRCLED_HANGUL_SYLLABLE" charPrIDRef="4294967295" checkable="1">^8</hh:paraHead>"##,
    r##"<hh:paraHead start="1" level="9" align="LEFT" useInstWidth="1" autoIndent="1" widthAdjust="0" textOffsetType="PERCENT" textOffset="50" numFormat="HANGUL_JAMO" charPrIDRef="4294967295" checkable="0"/>"##,
    r##"<hh:paraHead start="1" level="10" align="LEFT" useInstWidth="1" autoIndent="1" widthAdjust="0" textOffsetType="PERCENT" textOffset="50" numFormat="ROMAN_SMALL" charPrIDRef="4294967295" checkable="1"/>"##,
    r##"</hh:numbering></hh:numberings>"##,
);

/// The line spacing every paragraph shape shares: 160 % of the font's height
/// per line.
const LINE_SPACING: &str = r##"<hh:lineSpacing type="PERCENT" value="160" unit="HWPUNIT"/>"##;

/// A4 in HWPUNIT (1/7200 inch), with 10 mm margins on every side and no
/// header or footer. The text width is the page minus the left and right
/// margins.
const PAGE_WIDTH: u32 = 59_528;
const PAGE_HEIGHT: u32 = 84_186;
const MARGIN_LEFT: u32 = 2_835;
const MARGIN_RIGHT: u32 = 2_835;
const MARGIN_TOP: u32 = 2_835;
const MARGIN_BOTTOM: u32 = 2_835;
const MARGIN_HEADER: u32 = 0;
const MARGIN_FOOTER: u32 = 0;
const TEXT_WIDTH: u32 = PAGE_WIDTH - MARGIN_LEFT - MARGIN_RIGHT;

/// The cell padding inside a table cell.
const CELL_MARGIN_X: u32 = 283;
const CELL_MARGIN_Y: u32 = 141;
/// One column width as `text::columns` counts it is half an em of 10 pt text.
const HALF_EM: u32 = 500;
/// A line of 10 pt text at 160 % line spacing.
const LINE_HEIGHT: u32 = 1_600;

pub fn encode(document: &Document) -> Result<Vec<u8>, Error> {
    let (section_xml, images) = section(document);
    let content_xml = content(document, &images);
    let parts = [
        ("version.xml", version()),
        ("META-INF/container.xml", container()),
        ("META-INF/manifest.xml", manifest()),
        ("Contents/content.hpf", content_xml),
        ("Contents/header.xml", header(document)),
        ("Contents/section0.xml", section_xml),
    ];
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file("mimetype", options(CompressionMethod::Stored))
        .map_err(zip_error)?;
    writer
        .write_all(b"application/hwp+zip")
        .map_err(Error::Io)?;
    for (name, bytes) in parts {
        writer
            .start_file(name, options(CompressionMethod::Deflated))
            .map_err(zip_error)?;
        writer.write_all(bytes.as_bytes()).map_err(Error::Io)?;
    }
    for (name, png) in &images {
        writer
            .start_file(
                format!("BinData/{name}.png"),
                options(CompressionMethod::Deflated),
            )
            .map_err(zip_error)?;
        writer.write_all(png).map_err(Error::Io)?;
    }
    let cursor = writer.finish().map_err(zip_error)?;
    Ok(cursor.into_inner())
}

/// Every entry carries the same time, 1980-01-01, so the bytes do not change
/// between two runs.
fn options(compression: CompressionMethod) -> SimpleFileOptions {
    SimpleFileOptions::default()
        .compression_method(compression)
        .last_modified_time(DateTime::default())
}

fn zip_error(error: zip::result::ZipError) -> Error {
    match error {
        zip::result::ZipError::Io(error) => Error::Io(error),
        other => Error::Io(std::io::Error::other(other.to_string())),
    }
}

fn version() -> String {
    String::from(
        r##"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?><hv:HCFVersion xmlns:hv="http://www.hancom.co.kr/hwpml/2011/version" tagetApplication="WORDPROCESSOR" major="5" minor="1" micro="1" buildNumber="0" os="1" xmlVersion="1.5" application="GoodGood"/>"##,
    )
}

fn container() -> String {
    String::from(
        r##"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?><ocf:container xmlns:ocf="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:hpf="http://www.hancom.co.kr/schema/2011/hpf"><ocf:rootfiles><ocf:rootfile full-path="Contents/content.hpf" media-type="application/hwpml-package+xml"/></ocf:rootfiles></ocf:container>"##,
    )
}

fn manifest() -> String {
    String::from(
        r##"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?><odf:manifest xmlns:odf="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"/>"##,
    )
}

/// The package description: the title and language, and the header and the
/// section in reading order, with an item for every embedded picture.
fn content(document: &Document, images: &[(String, Vec<u8>)]) -> String {
    let mut out =
        String::from(r##"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?><opf:package "##);
    out.push_str(NAMESPACES);
    out.push_str(r##" version="" unique-identifier="" id=""><opf:metadata><opf:title>"##);
    xml(&document.title, &mut out);
    out.push_str("</opf:title><opf:language>");
    let language = document
        .language
        .split(['-', '_'])
        .next()
        .filter(|part| !part.is_empty())
        .unwrap_or("ko");
    xml(language, &mut out);
    out.push_str("</opf:language></opf:metadata>");
    out.push_str(
        r##"<opf:manifest><opf:item id="header" href="Contents/header.xml" media-type="application/xml"/><opf:item id="section0" href="Contents/section0.xml" media-type="application/xml"/>"##,
    );
    for (name, _) in images {
        let _ = write!(
            out,
            r##"<opf:item id="{name}" href="BinData/{name}.png" media-type="image/png" isEmbeded="1"/>"##,
        );
    }
    out.push_str(
        r##"</opf:manifest><opf:spine><opf:itemref idref="header" linear="yes"/><opf:itemref idref="section0" linear="yes"/></opf:spine></opf:package>"##,
    );
    out
}

/// The typeface name Hangul and the spreadsheet program look for.
fn face_name(font: Font) -> &'static str {
    match font {
        Font::System => "맑은 고딕",
        Font::Pretendard => "Pretendard",
        Font::Freesentation => "Freesentation",
    }
}

/// The document header: the fonts, borders, character and paragraph shapes
/// and styles the section refers to by id.
fn header(document: &Document) -> String {
    let mut face = String::new();
    xml(face_name(document.font), &mut face);
    let mut out =
        String::from(r##"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?><hh:head "##);
    out.push_str(NAMESPACES);
    out.push_str(r##" version="1.5" secCnt="1">"##);
    out.push_str(
        r##"<hh:beginNum page="1" footnote="1" endnote="1" pic="1" tbl="1" equation="1"/><hh:refList>"##,
    );
    out.push_str(r##"<hh:fontfaces itemCnt="7">"##);
    for lang in [
        "HANGUL", "LATIN", "HANJA", "JAPANESE", "OTHER", "SYMBOL", "USER",
    ] {
        let _ = write!(
            out,
            r##"<hh:fontface lang="{lang}" fontCnt="1"><hh:font id="0" face="{face}" type="TTF" isEmbedded="0"><hh:typeInfo familyType="FCAT_GOTHIC" weight="6" proportion="4" contrast="0" strokeVariation="1" armStyle="1" letterform="1" midline="1" xHeight="1"/></hh:font></hh:fontface>"##,
        );
    }
    out.push_str("</hh:fontfaces>");
    // 1: page border, 2: character background, 3: table cell, 4: shaded header cell,
    // 5: notice paragraph background and left bar.
    out.push_str(r##"<hh:borderFills itemCnt="5">"##);
    border_fill(&mut out, 1, "NONE", "0.1 mm", "#000000", None);
    border_fill(&mut out, 2, "NONE", "0.1 mm", "#000000", None);
    border_fill(&mut out, 3, "SOLID", "0.12 mm", COLOR_TABLE_BORDER, None);
    border_fill(
        &mut out,
        4,
        "SOLID",
        "0.12 mm",
        COLOR_TABLE_BORDER,
        Some(COLOR_TABLE_HEADER),
    );
    border_fill_sides(
        &mut out,
        5,
        [
            ("SOLID", "1.0 mm", COLOR_NOTICE_BAR),
            ("NONE", "0.1 mm", "#000000"),
            ("NONE", "0.1 mm", "#000000"),
            ("NONE", "0.1 mm", "#000000"),
        ],
        Some(COLOR_NOTICE_BG),
    );
    out.push_str("</hh:borderFills>");
    out.push_str(r##"<hh:charProperties itemCnt="9">"##);
    char_pr(&mut out, 0, 1000, false, COLOR_TEXT);
    char_pr(&mut out, 1, 1000, true, COLOR_TEXT);
    char_pr(&mut out, 2, 1400, true, COLOR_TEXT);
    char_pr(&mut out, 3, 1125, true, COLOR_TEXT);
    char_pr(&mut out, 4, 1125, true, COLOR_ACCENT_GOOD);
    char_pr(&mut out, 5, 1125, true, COLOR_ACCENT_VULNERABLE);
    char_pr(&mut out, 6, 1125, true, COLOR_ACCENT_MANUAL);
    char_pr(&mut out, 7, 1125, true, COLOR_ACCENT_NOT_APPLICABLE);
    char_pr(&mut out, 8, 1125, true, COLOR_ACCENT_UNREADABLE);
    out.push_str("</hh:charProperties>");
    out.push_str(
        r##"<hh:tabProperties itemCnt="3"><hh:tabPr id="0" autoTabLeft="0" autoTabRight="0"/><hh:tabPr id="1" autoTabLeft="1" autoTabRight="0"/><hh:tabPr id="2" autoTabLeft="0" autoTabRight="1"/></hh:tabProperties>"##,
    );
    out.push_str(NUMBERINGS);
    para_properties(&mut out);
    out.push_str(
        r##"<hh:styles itemCnt="1"><hh:style id="0" type="PARA" name="바탕글" engName="Normal" paraPrIDRef="0" charPrIDRef="0" nextStyleIDRef="0" langID="1042" lockForm="0"/></hh:styles>"##,
    );
    out.push_str(
        r##"</hh:refList><hh:compatibleDocument targetProgram="HWP201X"><hh:layoutCompatibility/></hh:compatibleDocument><hh:docOption><hh:linkinfo path="" pageInherit="0" footnoteInherit="0"/></hh:docOption><hh:trackchageConfig flags="56"/></hh:head>"##,
    );
    out
}

fn border_fill(
    out: &mut String,
    id: u32,
    line: &str,
    width: &str,
    color: &str,
    fill: Option<&str>,
) {
    border_fill_sides(
        out,
        id,
        [
            (line, width, color),
            (line, width, color),
            (line, width, color),
            (line, width, color),
        ],
        fill,
    );
}

fn border_fill_sides(
    out: &mut String,
    id: u32,
    borders: [(&str, &str, &str); 4],
    fill: Option<&str>,
) {
    let _ = write!(
        out,
        r##"<hh:borderFill id="{id}" threeD="0" shadow="0" centerLine="NONE" breakCellSeparateLine="0"><hh:slash type="NONE" Crooked="0" isCounter="0"/><hh:backSlash type="NONE" Crooked="0" isCounter="0"/>"##,
    );
    for (side, (line, width, color)) in ["leftBorder", "rightBorder", "topBorder", "bottomBorder"]
        .into_iter()
        .zip(borders)
    {
        let _ = write!(
            out,
            r##"<hh:{side} type="{line}" width="{width}" color="{color}"/>"##,
        );
    }
    out.push_str(r##"<hh:diagonal type="SOLID" width="0.1 mm" color="#000000"/>"##);
    if let Some(color) = fill {
        let _ = write!(
            out,
            r##"<hc:fillBrush><hc:winBrush faceColor="{color}" hatchColor="#999999" alpha="0"/></hc:fillBrush>"##,
        );
    }
    out.push_str("</hh:borderFill>");
}

fn char_pr(out: &mut String, id: u32, height: u32, bold: bool, color: &str) {
    let _ = write!(
        out,
        r##"<hh:charPr id="{id}" height="{height}" textColor="{color}" shadeColor="none" useFontSpace="0" useKerning="0" symMark="NONE" borderFillIDRef="2">"##,
    );
    lang_attrs(out, "hh:fontRef", "0");
    lang_attrs(out, "hh:ratio", "100");
    lang_attrs(out, "hh:spacing", "0");
    lang_attrs(out, "hh:relSz", "100");
    lang_attrs(out, "hh:offset", "0");
    if bold {
        out.push_str("<hh:bold/>");
    }
    out.push_str(
        r##"<hh:underline type="NONE" shape="SOLID" color="#000000"/><hh:strikeout shape="NONE" color="#000000"/><hh:outline type="NONE"/><hh:shadow type="NONE" color="#C0C0C0" offsetX="10" offsetY="10"/></hh:charPr>"##,
    );
}

fn title_char_pr(accent: Option<Accent>) -> u8 {
    match accent {
        Some(Accent::Good) => 4,
        Some(Accent::Vulnerable) => 5,
        Some(Accent::Manual) => 6,
        Some(Accent::NotApplicable) => 7,
        Some(Accent::Unreadable) => 8,
        None => 3,
    }
}

fn lang_attrs(out: &mut String, tag: &str, value: &str) {
    let _ = write!(
        out,
        r##"<{tag} hangul="{value}" latin="{value}" hanja="{value}" japanese="{value}" other="{value}" symbol="{value}" user="{value}"/>"##,
    );
}

/// Paragraph shapes: 0 left, 1 center, 2 right, 3 record title with space
/// below, 4 notice with the shaded background and left bar.
fn para_properties(out: &mut String) {
    out.push_str(r##"<hh:paraProperties itemCnt="5">"##);
    para_pr(out, 0, "LEFT", 0, 0, 0, 0, false, 2, 0, 0, 0, 0);
    para_pr(out, 1, "CENTER", 0, 0, 0, 0, false, 2, 0, 0, 0, 0);
    para_pr(out, 2, "RIGHT", 0, 0, 0, 0, false, 2, 0, 0, 0, 0);
    para_pr(out, 3, "LEFT", 0, 0, 0, 450, true, 2, 0, 0, 0, 0);
    para_pr(out, 4, "LEFT", 0, 0, 0, 0, false, 5, 900, 900, 450, 450);
    out.push_str("</hh:paraProperties>");
}

#[allow(clippy::too_many_arguments)]
fn para_pr(
    out: &mut String,
    id: u32,
    horizontal: &str,
    left: u32,
    right: u32,
    prev: u32,
    next: u32,
    keep_with_next: bool,
    border_fill: u32,
    offset_left: u32,
    offset_right: u32,
    offset_top: u32,
    offset_bottom: u32,
) {
    let margin = format!(
        r##"<hh:margin><hc:intent value="0" unit="HWPUNIT"/><hc:left value="{left}" unit="HWPUNIT"/><hc:right value="{right}" unit="HWPUNIT"/><hc:prev value="{prev}" unit="HWPUNIT"/><hc:next value="{next}" unit="HWPUNIT"/></hh:margin>{LINE_SPACING}"##
    );
    let _ = write!(
        out,
        r##"<hh:paraPr id="{id}" tabPrIDRef="0" condense="0" fontLineHeight="0" snapToGrid="1" suppressLineNumbers="0" checked="0" textDir="LTR"><hh:align horizontal="{horizontal}" vertical="BASELINE"/><hh:heading type="NONE" idRef="0" level="0"/><hh:breakSetting breakLatinWord="KEEP_WORD" breakNonLatinWord="KEEP_WORD" widowOrphan="0" keepWithNext="{}" keepLines="0" pageBreakBefore="0" lineWrap="BREAK"/><hh:autoSpacing eAsianEng="0" eAsianNum="0"/><hp:switch><hp:case hp:required-namespace="http://www.hancom.co.kr/hwpml/2016/HwpUnitChar">{margin}</hp:case><hp:default>{margin}</hp:default></hp:switch><hh:border borderFillIDRef="{border_fill}" offsetLeft="{offset_left}" offsetRight="{offset_right}" offsetTop="{offset_top}" offsetBottom="{offset_bottom}" connect="0" ignoreMargin="0"/></hh:paraPr>"##,
        u8::from(keep_with_next),
    );
}

fn section(document: &Document) -> (String, Vec<(String, Vec<u8>)>) {
    let mut section = Section::new();
    for sheet in &document.sheets {
        section.sheet(sheet);
    }
    let mut out =
        String::from(r##"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?><hs:sec "##);
    out.push_str(NAMESPACES);
    out.push('>');
    out.push_str(&section.body);
    out.push_str("</hs:sec>");
    (out, section.images)
}

/// The section while it is written.
struct Section {
    body: String,
    next_paragraph: u32,
    next_table: u32,
    next_picture: u32,
    images: Vec<(String, Vec<u8>)>,
    page_break: bool,
    first_sheet: bool,
}

impl Section {
    fn new() -> Self {
        let mut section = Self {
            body: String::new(),
            next_paragraph: 0,
            next_table: 1,
            next_picture: 1_000_000,
            images: Vec::new(),
            page_break: false,
            first_sheet: true,
        };
        section.page_setup();
        section
    }

    /// Stores one picture among the package's BinData and returns its object
    /// id and manifest id.
    fn add_picture(&mut self, png: &[u8]) -> (u32, String) {
        self.next_picture += 1;
        let manifest = format!("image{}", self.images.len() + 1);
        self.images.push((manifest.clone(), png.to_vec()));
        (self.next_picture, manifest)
    }

    fn paragraph_id(&mut self) -> u32 {
        let id = self.next_paragraph;
        self.next_paragraph += 1;
        id
    }

    /// The first paragraph declares the page and its single column.
    fn page_setup(&mut self) {
        let id = self.paragraph_id();
        let _ = write!(
            self.body,
            r##"<hp:p id="{id}" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0"><hp:run charPrIDRef="0"><hp:secPr id="" textDirection="HORIZONTAL" spaceColumns="1134" tabStop="8000" tabStopVal="4000" tabStopUnit="HWPUNIT" outlineShapeIDRef="1" memoShapeIDRef="0" textVerticalWidthHead="0" masterPageCnt="0"><hp:grid lineGrid="0" charGrid="0" wonggojiFormat="0"/><hp:startNum pageStartsOn="BOTH" page="0" pic="0" tbl="0" equation="0"/><hp:visibility hideFirstHeader="0" hideFirstFooter="0" hideFirstMasterPage="0" border="SHOW_ALL" fill="SHOW_ALL" hideFirstPageNum="0" hideFirstEmptyLine="0" showLineNumber="0"/><hp:lineNumberShape restartType="0" countBy="0" distance="0" startNumber="0"/><hp:pagePr landscape="WIDELY" width="{PAGE_WIDTH}" height="{PAGE_HEIGHT}" gutterType="LEFT_ONLY"><hp:margin header="{MARGIN_HEADER}" footer="{MARGIN_FOOTER}" gutter="0" left="{MARGIN_LEFT}" right="{MARGIN_RIGHT}" top="{MARGIN_TOP}" bottom="{MARGIN_BOTTOM}"/></hp:pagePr>"##,
        );
        self.body.push_str(
            r##"<hp:footNotePr><hp:autoNumFormat type="DIGIT" userChar="" prefixChar="" suffixChar=")" supscript="0"/><hp:noteLine length="-1" type="SOLID" width="0.12 mm" color="#000000"/><hp:noteSpacing betweenNotes="283" belowLine="567" aboveLine="850"/><hp:numbering type="CONTINUOUS" newNum="1"/><hp:placement place="EACH_COLUMN" beneathText="0"/></hp:footNotePr><hp:endNotePr><hp:autoNumFormat type="DIGIT" userChar="" prefixChar="" suffixChar=")" supscript="0"/><hp:noteLine length="14692344" type="SOLID" width="0.12 mm" color="#000000"/><hp:noteSpacing betweenNotes="0" belowLine="567" aboveLine="850"/><hp:numbering type="CONTINUOUS" newNum="1"/><hp:placement place="END_OF_DOCUMENT" beneathText="0"/></hp:endNotePr>"##,
        );
        for page_type in ["BOTH", "EVEN", "ODD"] {
            let _ = write!(
                self.body,
                r##"<hp:pageBorderFill type="{page_type}" borderFillIDRef="1" textBorder="PAPER" headerInside="0" footerInside="0" fillArea="PAPER"><hp:offset left="1417" right="1417" top="1417" bottom="1417"/></hp:pageBorderFill>"##,
            );
        }
        self.body.push_str(
            r##"</hp:secPr><hp:ctrl><hp:colPr id="" type="NEWSPAPER" layout="LEFT" colCount="1" sameSz="1" sameGap="0"/></hp:ctrl></hp:run><hp:run charPrIDRef="0"><hp:t/></hp:run></hp:p>"##,
        );
    }

    fn sheet(&mut self, sheet: &Sheet) {
        // The sheet's heading is a block of its own; every sheet after the
        // first starts on a new page.
        if !self.first_sheet {
            self.page_break = true;
        }
        self.first_sheet = false;
        for block in &sheet.blocks {
            match block {
                Block::Heading(level, text) => {
                    let char_pr = if *level <= 2 { 2 } else { 3 };
                    self.paragraph(0, text, char_pr, char_pr);
                }
                Block::Fields(fields) => {
                    for field in fields {
                        let text = labeled(&field.label, &field.value);
                        self.paragraph(0, &text, 0, 1);
                    }
                }
                Block::Paragraph(paragraph) => {
                    let para_pr = match paragraph.kind {
                        ParagraphKind::Text => 0,
                        ParagraphKind::Notice => 4,
                    };
                    self.paragraph(para_pr, &paragraph.text, 0, 1);
                }
                Block::List(items) => {
                    for item in items {
                        self.paragraph(0, &bulleted(item), 0, 1);
                    }
                }
                Block::Table(table) => {
                    let header: Vec<(Text, Align)> = table
                        .header
                        .iter()
                        .map(|c| (c.text.clone(), c.align))
                        .collect();
                    let rows: Vec<Vec<(Text, Align)>> = table
                        .rows
                        .iter()
                        .map(|row| row.iter().map(|c| (c.text.clone(), c.align)).collect())
                        .collect();
                    self.table(&header, &rows);
                }
                Block::Records(records) => {
                    for (index, record) in records.items.iter().enumerate() {
                        if index > 0 {
                            self.paragraph(0, &Text::default(), 0, 0);
                        }
                        self.record(record);
                    }
                }
                Block::PageBreak => {
                    self.page_break = true;
                }
            }
        }
    }

    fn open_paragraph(&mut self, para_pr: u8, id: u32) {
        let _ = write!(
            self.body,
            r##"<hp:p id="{id}" paraPrIDRef="{para_pr}" styleIDRef="0" pageBreak="{}" columnBreak="0" merged="0">"##,
            u8::from(self.page_break),
        );
        self.page_break = false;
    }

    fn paragraph(&mut self, para_pr: u8, text: &Text, char_pr: u8, bold_pr: u8) {
        let id = self.paragraph_id();
        self.open_paragraph(para_pr, id);
        push_runs(&mut self.body, text, char_pr, bold_pr);
        self.body.push_str("</hp:p>");
    }

    /// One item of the record list as a bordered table box: the title merged
    /// across both columns in bold with the status colour, then a label cell
    /// and a value cell for every part in reading order. A picture takes a
    /// merged row of its own.
    fn record(&mut self, record: &Record) {
        let title_pr = title_char_pr(record.accent);
        enum Row {
            Labeled(Text, Text),
            Picture { png: Vec<u8> },
        }
        let mut rows: Vec<Row> = Vec::with_capacity(record.items.len());
        let mut labeled: Vec<(Text, Text)> = Vec::new();
        for item in &record.items {
            match item {
                RecordItem::Field(field) => {
                    let pair = (Text::from(field.label.clone()), field.value.clone());
                    labeled.push(pair.clone());
                    rows.push(Row::Labeled(pair.0, pair.1));
                }
                RecordItem::List { label, items } => {
                    let mut value = Text::default();
                    for (index, item) in items.iter().enumerate() {
                        if index > 0 {
                            value.0.push(crate::text::Span::new("\n"));
                        }
                        value.0.extend(bulleted(item).0);
                    }
                    let pair = (Text::from(label.clone()), value);
                    labeled.push(pair.clone());
                    rows.push(Row::Labeled(pair.0, pair.1));
                }
                RecordItem::Blank(label) => {
                    let pair = (Text::from(label.clone()), Text::default());
                    labeled.push(pair.clone());
                    rows.push(Row::Labeled(pair.0, pair.1));
                }
                RecordItem::Picture { png, .. } if crate::picture::size(png).is_some() => {
                    rows.push(Row::Picture { png: png.clone() });
                }
                RecordItem::Picture { .. } => {}
            }
        }
        let widths = record_widths(&labeled);
        let title_height = row_height(&[&record.title], &[TEXT_WIDTH]);
        let heights: Vec<u32> = rows
            .iter()
            .map(|row| match row {
                Row::Labeled(label, value) => row_height(&[label, value], &widths),
                Row::Picture { png } => {
                    let (w, h) = crate::picture::size(png).unwrap_or_default();
                    let (_, height) = picture_size(w, h);
                    height + 2 * CELL_MARGIN_Y
                }
            })
            .collect();
        let total_height = title_height + heights.iter().sum::<u32>();
        let row_count = rows.len() + 1;
        let last_row = row_count - 1;
        let table_id = self.next_table;
        self.next_table += 1;
        let id = self.paragraph_id();
        self.open_paragraph(0, id);
        let _ = write!(
            self.body,
            r##"<hp:run charPrIDRef="0"><hp:tbl id="{table_id}" zOrder="0" numberingType="TABLE" textWrap="TOP_AND_BOTTOM" textFlow="BOTH_SIDES" lock="0" dropcapstyle="None" pageBreak="CELL" repeatHeader="1" rowCnt="{row_count}" colCnt="2" cellSpacing="0" borderFillIDRef="3" noAdjust="0"><hp:sz width="{TEXT_WIDTH}" widthRelTo="ABSOLUTE" height="{total_height}" heightRelTo="ABSOLUTE" protect="0"/><hp:pos treatAsChar="0" affectLSpacing="0" flowWithText="1" allowOverlap="0" holdAnchorAndSO="0" vertRelTo="PARA" horzRelTo="COLUMN" vertAlign="TOP" horzAlign="LEFT" vertOffset="0" horzOffset="0"/><hp:outMargin left="{CELL_MARGIN_X}" right="{CELL_MARGIN_X}" top="{CELL_MARGIN_Y}" bottom="{CELL_MARGIN_Y}"/><hp:inMargin left="{CELL_MARGIN_X}" right="{CELL_MARGIN_X}" top="{CELL_MARGIN_Y}" bottom="{CELL_MARGIN_Y}"/><hp:cellzoneList><hp:cellzone startRowAddr="0" startColAddr="0" endRowAddr="{last_row}" endColAddr="1" borderFillIDRef="3"/></hp:cellzoneList>"##,
        );
        self.body.push_str("<hp:tr>");
        self.cell(
            0,
            0,
            2,
            1,
            TEXT_WIDTH,
            title_height,
            true,
            4,
            "CENTER",
            |body| push_runs(body, &record.title, title_pr, title_pr),
        );
        self.body.push_str("</hp:tr>");
        for (row_index, row) in rows.iter().enumerate() {
            let row_number = (row_index + 1) as u32;
            let height = heights[row_index];
            self.body.push_str("<hp:tr>");
            match row {
                Row::Labeled(label, value) => {
                    self.cell(
                        row_number,
                        0,
                        1,
                        1,
                        widths[0],
                        height,
                        false,
                        3,
                        "TOP",
                        |body| push_runs(body, label, 1, 1),
                    );
                    self.cell(
                        row_number,
                        1,
                        1,
                        1,
                        widths[1],
                        height,
                        false,
                        3,
                        "TOP",
                        |body| push_runs(body, value, 0, 1),
                    );
                }
                Row::Picture { png } => {
                    let (pixel_width, pixel_height) = crate::picture::size(png).unwrap_or((1, 1));
                    let (width, picture_height) = picture_size(pixel_width, pixel_height);
                    let (object_id, manifest_id) = self.add_picture(png);
                    self.cell(
                        row_number,
                        0,
                        2,
                        1,
                        TEXT_WIDTH,
                        height,
                        false,
                        3,
                        "CENTER",
                        |body| {
                            push_picture(body, object_id, &manifest_id, width, picture_height);
                        },
                    );
                }
            }
            self.body.push_str("</hp:tr>");
        }
        self.body.push_str("</hp:tbl></hp:run></hp:p>");
    }

    /// One cell of a record table. A merged cell sets its span and width;
    /// the columns it covers get no `<hp:tc>`.
    #[allow(clippy::too_many_arguments)]
    fn cell(
        &mut self,
        row: u32,
        col: u32,
        col_span: u32,
        row_span: u32,
        width: u32,
        height: u32,
        header: bool,
        fill: u32,
        vertical: &str,
        write: impl FnOnce(&mut String),
    ) {
        let _ = write!(
            self.body,
            r##"<hp:tc name="" header="{}" hasMargin="0" protect="0" editable="0" dirty="0" borderFillIDRef="{fill}"><hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="{vertical}" linkListIDRef="0" linkListNextIDRef="0" textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0">"##,
            u8::from(header),
        );
        let id = self.next_paragraph;
        self.next_paragraph += 1;
        let _ = write!(
            self.body,
            r##"<hp:p id="{id}" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0">"##,
        );
        write(&mut self.body);
        let _ = write!(
            self.body,
            r##"</hp:p></hp:subList><hp:cellAddr colAddr="{col}" rowAddr="{row}"/><hp:cellSpan colSpan="{col_span}" rowSpan="{row_span}"/><hp:cellSz width="{width}" height="{height}"/><hp:cellMargin left="{CELL_MARGIN_X}" right="{CELL_MARGIN_X}" top="{CELL_MARGIN_Y}" bottom="{CELL_MARGIN_Y}"/></hp:tc>"##,
        );
    }

    /// Writes a table as a paragraph of its own. The header row repeats on
    /// every page.
    fn table(&mut self, header: &[(Text, Align)], rows: &[Vec<(Text, Align)>]) {
        let count = header
            .len()
            .max(rows.iter().map(Vec::len).max().unwrap_or(0));
        if count == 0 {
            return;
        }
        let widths = column_widths(header, rows, count);
        let row_count = rows.len() + 1;
        // The first row is the header; every row is as tall as its tallest cell.
        let mut heights: Vec<u32> = Vec::with_capacity(row_count);
        let header_texts: Vec<&Text> = header.iter().map(|(text, _)| text).collect();
        heights.push(row_height(&header_texts, &widths));
        for row in rows {
            let texts: Vec<&Text> = row.iter().map(|(text, _)| text).collect();
            heights.push(row_height(&texts, &widths));
        }
        let total_height: u32 = heights.iter().sum();
        let table_id = self.next_table;
        self.next_table += 1;
        let id = self.paragraph_id();
        self.open_paragraph(0, id);
        let last_row = row_count - 1;
        let last_col = count - 1;
        let _ = write!(
            self.body,
            r##"<hp:run charPrIDRef="0"><hp:tbl id="{table_id}" zOrder="0" numberingType="TABLE" textWrap="TOP_AND_BOTTOM" textFlow="BOTH_SIDES" lock="0" dropcapstyle="None" pageBreak="CELL" repeatHeader="1" rowCnt="{row_count}" colCnt="{count}" cellSpacing="0" borderFillIDRef="3" noAdjust="0"><hp:sz width="{TEXT_WIDTH}" widthRelTo="ABSOLUTE" height="{total_height}" heightRelTo="ABSOLUTE" protect="0"/><hp:pos treatAsChar="0" affectLSpacing="0" flowWithText="1" allowOverlap="0" holdAnchorAndSO="0" vertRelTo="PARA" horzRelTo="COLUMN" vertAlign="TOP" horzAlign="LEFT" vertOffset="0" horzOffset="0"/><hp:outMargin left="{CELL_MARGIN_X}" right="{CELL_MARGIN_X}" top="{CELL_MARGIN_Y}" bottom="{CELL_MARGIN_Y}"/><hp:inMargin left="{CELL_MARGIN_X}" right="{CELL_MARGIN_X}" top="{CELL_MARGIN_Y}" bottom="{CELL_MARGIN_Y}"/><hp:cellzoneList><hp:cellzone startRowAddr="0" startColAddr="0" endRowAddr="{last_row}" endColAddr="{last_col}" borderFillIDRef="3"/></hp:cellzoneList>"##,
        );
        let empty = Text::default();
        let mut header_cells: Vec<(&Text, Align)> = Vec::with_capacity(count);
        for col in 0..count {
            match header.get(col) {
                Some((text, align)) => header_cells.push((text, *align)),
                None => header_cells.push((&empty, Align::Start)),
            }
        }
        self.row(0, &header_cells, &widths, heights[0], true);
        for (index, row) in rows.iter().enumerate() {
            let mut cells: Vec<(&Text, Align)> = Vec::with_capacity(count);
            for col in 0..count {
                match row.get(col) {
                    Some((text, align)) => cells.push((text, *align)),
                    None => cells.push((&empty, Align::Start)),
                }
            }
            self.row(index + 1, &cells, &widths, heights[index + 1], false);
        }
        self.body.push_str("</hp:tbl></hp:run></hp:p>");
    }

    fn row(
        &mut self,
        row_index: usize,
        cells: &[(&Text, Align)],
        widths: &[u32],
        height: u32,
        header: bool,
    ) {
        self.body.push_str("<hp:tr>");
        for (col, width) in widths.iter().enumerate() {
            let (text, align) = cells[col];
            let fill = if header { 4 } else { 3 };
            let vertical = if header { "CENTER" } else { "TOP" };
            let _ = write!(
                self.body,
                r##"<hp:tc name="" header="{}" hasMargin="0" protect="0" editable="0" dirty="0" borderFillIDRef="{fill}"><hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="{vertical}" linkListIDRef="0" linkListNextIDRef="0" textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0">"##,
                u8::from(header),
            );
            let id = self.next_paragraph;
            self.next_paragraph += 1;
            let para = match align {
                Align::Start => 0,
                Align::Center => 1,
                Align::End => 2,
            };
            let _ = write!(
                self.body,
                r##"<hp:p id="{id}" paraPrIDRef="{para}" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0">"##,
            );
            if header {
                push_runs(&mut self.body, text, 1, 1);
            } else {
                push_runs(&mut self.body, text, 0, 1);
            }
            let _ = write!(
                self.body,
                r##"</hp:p></hp:subList><hp:cellAddr colAddr="{col}" rowAddr="{row_index}"/><hp:cellSpan colSpan="1" rowSpan="1"/><hp:cellSz width="{width}" height="{height}"/><hp:cellMargin left="{CELL_MARGIN_X}" right="{CELL_MARGIN_X}" top="{CELL_MARGIN_Y}" bottom="{CELL_MARGIN_Y}"/></hp:tc>"##,
            );
        }
        self.body.push_str("</hp:tr>");
    }
}

/// Fits a picture inside the cell's text width and a page's worth of height,
/// in HWPUNIT, keeping its ratio.
fn picture_size(width: u32, height: u32) -> (u32, u32) {
    /// Keeps a tall picture from being taller than most of a page.
    const MAX_PICTURE_HEIGHT: u32 = 45_000;
    let available = TEXT_WIDTH.saturating_sub(2 * CELL_MARGIN_X).max(1);
    let width = u64::from(width.max(1));
    let height = u64::from(height.max(1));
    let available = u64::from(available);
    let max_height = u64::from(MAX_PICTURE_HEIGHT);
    let (fit_width, fit_height) = if max_height * width >= available * height {
        let fit_height = (available * height + width / 2) / width;
        (available, fit_height.min(max_height))
    } else {
        let fit_width = (max_height * width + height / 2) / height;
        (fit_width.min(available), max_height)
    };
    (
        u32::try_from(fit_width).unwrap_or(1).max(1),
        u32::try_from(fit_height).unwrap_or(1).max(1),
    )
}

/// A `<hp:pic>` with its `<hc:img>` pointing at the manifest item.
fn push_picture(out: &mut String, id: u32, manifest_id: &str, w: u32, h: u32) {
    let _ = write!(
        out,
        r##"<hp:run charPrIDRef="0"><hp:pic id="{id}" zOrder="0" numberingType="PICTURE" textWrap="TOP_AND_BOTTOM" textFlow="BOTH_SIDES" lock="0" dropcapstyle="None" href="" groupLevel="0" instid="{id}" reverse="0"><hp:offset x="0" y="0"/><hp:orgSz width="{w}" height="{h}"/><hp:curSz width="{w}" height="{h}"/><hp:flip horizontal="0" vertical="0"/><hp:rotationInfo angle="0" centerX="{cx}" centerY="{cy}" rotateimage="1"/><hp:renderingInfo><hc:transMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0" e7="0" e8="0" e9="1"/><hc:scaMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0" e7="0" e8="0" e9="1"/><hc:rotMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0" e7="0" e8="0" e9="1"/></hp:renderingInfo><hp:imgRect><hc:pt0 x="0" y="0"/><hc:pt1 x="{w}" y="0"/><hc:pt2 x="{w}" y="{h}"/><hc:pt3 x="0" y="{h}"/></hp:imgRect><hp:imgClip left="0" right="{w}" top="0" bottom="{h}"/><hp:inMargin left="0" right="0" top="0" bottom="0"/><hp:imgDim dimwidth="{w}" dimheight="{h}"/><hc:img binaryItemIDRef="{manifest_id}" bright="0" contrast="0" effect="REAL_PIC" alpha="0"/><hp:effects/><hp:sz width="{w}" widthRelTo="ABSOLUTE" height="{h}" heightRelTo="ABSOLUTE" protect="0"/><hp:pos treatAsChar="1" affectLSpacing="0" flowWithText="1" allowOverlap="0" holdAnchorAndSO="0" vertRelTo="PARA" horzRelTo="COLUMN" vertAlign="TOP" horzAlign="CENTER" vertOffset="0" horzOffset="0"/><hp:outMargin left="0" right="0" top="0" bottom="0"/></hp:pic><hp:t/></hp:run>"##,
        cx = w / 2,
        cy = h / 2,
    );
}

/// `label: ` in bold, then the value.
fn labeled(label: &str, value: &Text) -> Text {
    let mut text = Text::from(vec![crate::text::Span::bold(format!("{label}: "))]);
    text.0.extend(value.0.iter().cloned());
    text
}

fn bulleted(item: &Text) -> Text {
    let mut text = Text::plain("• ");
    text.0.extend(item.0.iter().cloned());
    text
}

/// Each span becomes a run: bold spans take `bold_pr`, the rest `char_pr`.
/// A newline inside a span is a `<hp:lineBreak/>` inside its text. Neighbouring
/// spans of the same weight share one run.
fn push_runs(out: &mut String, text: &Text, char_pr: u8, bold_pr: u8) {
    let mut runs: Vec<(bool, String)> = Vec::new();
    for span in &text.0 {
        let mut inner = String::new();
        let mut piece = String::new();
        for ch in span.text.chars() {
            if ch == '\n' {
                xml(&piece, &mut inner);
                piece.clear();
                inner.push_str("<hp:lineBreak/>");
            } else {
                piece.push(ch);
            }
        }
        xml(&piece, &mut inner);
        if inner.is_empty() {
            continue;
        }
        match runs.last_mut() {
            Some((bold, existing)) if *bold == span.bold => existing.push_str(&inner),
            _ => runs.push((span.bold, inner)),
        }
    }
    if runs.is_empty() {
        let _ = write!(out, r#"<hp:run charPrIDRef="{char_pr}"><hp:t/></hp:run>"#);
        return;
    }
    for (bold, inner) in runs {
        let char_pr = if bold { bold_pr } else { char_pr };
        let _ = write!(
            out,
            r#"<hp:run charPrIDRef="{char_pr}"><hp:t>{inner}</hp:t></hp:run>"#,
        );
    }
}

/// The widest text of the column, in `text::columns` units.
fn weight(text: &Text) -> u64 {
    text.flat()
        .split('\n')
        .map(|line| u64::from(u32::try_from(columns(line)).unwrap_or(u32::MAX)))
        .max()
        .unwrap_or(0)
        .clamp(6, 80)
}

/// Column widths for a record box: the label column takes what its labels
/// need and the value column takes the rest of the text width.
fn record_widths(rows: &[(Text, Text)]) -> [u32; 2] {
    let mut label_weight = 6u64;
    let mut value_weight = 6u64;
    for (label, value) in rows {
        label_weight = label_weight.max(weight(label));
        value_weight = value_weight.max(weight(value));
    }
    let total = label_weight + value_weight;
    let label = (label_weight * u64::from(TEXT_WIDTH) / total) as u32;
    [label, TEXT_WIDTH - label]
}

/// Column widths that share the text width by how much each column holds.
fn column_widths(header: &[(Text, Align)], rows: &[Vec<(Text, Align)>], count: usize) -> Vec<u32> {
    let mut weights = vec![6u64; count];
    for (column, (text, _)) in header.iter().enumerate().take(count) {
        weights[column] = weights[column].max(weight(text));
    }
    for row in rows {
        for (column, (text, _)) in row.iter().enumerate().take(count) {
            weights[column] = weights[column].max(weight(text));
        }
    }
    let total: u64 = weights.iter().sum();
    let mut widths: Vec<u32> = weights
        .iter()
        .map(|weight| (weight * u64::from(TEXT_WIDTH) / total) as u32)
        .collect();
    let remainder = TEXT_WIDTH.saturating_sub(widths.iter().sum::<u32>());
    if let Some(last) = widths.last_mut() {
        *last += remainder;
    }
    widths
}

/// The lines a cell's text takes in `width`, at least one.
fn lines_in(text: &Text, width: u32) -> u32 {
    let inner = width.saturating_sub(2 * CELL_MARGIN_X).max(HALF_EM);
    let per_line = (inner / HALF_EM).max(1);
    text.flat()
        .split('\n')
        .map(|line| {
            let wide = u32::try_from(columns(line)).unwrap_or(u32::MAX);
            wide.saturating_add(per_line - 1) / per_line
        })
        .sum::<u32>()
        .max(1)
}

/// A row as tall as its tallest cell.
fn row_height(texts: &[&Text], widths: &[u32]) -> u32 {
    let lines = texts
        .iter()
        .enumerate()
        .map(|(column, text)| lines_in(text, widths[column]))
        .max()
        .unwrap_or(1);
    lines * LINE_HEIGHT + 2 * CELL_MARGIN_Y
}

#[cfg(test)]
mod tests {
    use super::{TEXT_WIDTH, column_widths, lines_in};
    use crate::{Align, Text};

    #[test]
    fn columns_share_the_text_width_and_add_up_to_it() {
        let header = [
            (Text::from("ID"), Align::Start),
            (Text::from("제목"), Align::Start),
        ];
        let rows = vec![vec![
            (Text::from("W-01"), crate::Align::Start),
            (
                Text::from("사용자 계정과 암호 정책이 적절하게 설정되어 있는가"),
                crate::Align::Start,
            ),
        ]];
        let widths = column_widths(&header, &rows, 2);
        assert_eq!(widths.iter().sum::<u32>(), TEXT_WIDTH);
        assert!(widths[1] > widths[0]);
    }

    #[test]
    fn a_long_cell_takes_more_lines_than_a_short_one() {
        let short = lines_in(&Text::from("W-01"), 5000);
        let long = lines_in(
            &Text::from("가나다라마바사아자차카타파하가나다라마바사"),
            5000,
        );
        assert_eq!(short, 1);
        assert!(long > 1);
    }
}
