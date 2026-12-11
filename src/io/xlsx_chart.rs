//! Charts in xlsx files: writing PotatoSheet's charts as DrawingML chart
//! parts (with cached values, so other programs draw them straight away),
//! and reading charts back, both PotatoSheet's own (which become editable
//! again) and other programs' (shown as a preview and kept unchanged).

use std::fmt::Write as _;

use crate::io::xml::{self, get, Event, Reader};
use crate::model::chart::{ChartKind, ChartSeries, ChartSpec};
use crate::model::kept::ChartPreview;
use crate::model::Workbook;

/// Marks a chart part written by PotatoSheet: it is read back as an
/// editable chart. Other programs ignore it.
const MARK: &str = "urn:potatosheet:chart";
const C_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub(crate) const CHART_TYPE: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";
pub(crate) const CHART_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart";
const EMU_PER_PX: f64 = 9525.0;

// =================================================================== writing

fn str_ref(out: &mut String, f: &str, values: &[String]) {
    let _ = write!(out, "<c:strRef><c:f>{}</c:f><c:strCache><c:ptCount val=\"{}\"/>", xml::text(f, true), values.len());
    for (i, v) in values.iter().enumerate() {
        let _ = write!(out, "<c:pt idx=\"{}\"><c:v>{}</c:v></c:pt>", i, xml::text(v, true));
    }
    out.push_str("</c:strCache></c:strRef>");
}

fn num_ref(out: &mut String, f: &str, values: &[Option<f64>]) {
    let _ = write!(out, "<c:numRef><c:f>{}</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val=\"{}\"/>", xml::text(f, true), values.len());
    for (i, v) in values.iter().enumerate() {
        if let Some(n) = v {
            let _ = write!(out, "<c:pt idx=\"{}\"><c:v>{}</c:v></c:pt>", i, crate::model::cell::number_text(*n));
        }
    }
    out.push_str("</c:numCache></c:numRef>");
}

fn cat_axis(out: &mut String, id: u32, cross: u32, pos: &str) {
    let _ = write!(
        out,
        "<c:catAx><c:axId val=\"{}\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"{}\"/>\
         <c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:majorTickMark val=\"none\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"nextTo\"/>\
         <c:crossAx val=\"{}\"/><c:crosses val=\"autoZero\"/><c:auto val=\"1\"/><c:lblAlgn val=\"ctr\"/><c:lblOffset val=\"100\"/><c:noMultiLvlLbl val=\"0\"/></c:catAx>",
        id, pos, cross
    );
}

fn val_axis(out: &mut String, id: u32, cross: u32, pos: &str, grid: bool) {
    let grid = if grid { "<c:majorGridlines/>" } else { "" };
    let _ = write!(
        out,
        "<c:valAx><c:axId val=\"{}\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"{}\"/>{}\
         <c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:majorTickMark val=\"none\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"nextTo\"/>\
         <c:crossAx val=\"{}\"/><c:crosses val=\"autoZero\"/><c:crossBetween val=\"between\"/></c:valAx>",
        id, pos, grid, cross
    );
}

/// A chart part for `spec`, with the values it shows now cached.
pub(crate) fn chart_xml(spec: &ChartSpec, wb: &Workbook) -> String {
    let data = spec.data(wb);
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<c:chartSpace xmlns:c=\"{}\" xmlns:a=\"{}\" xmlns:r=\"{}\"><c:roundedCorners val=\"0\"/><c:chart>",
        C_NS, A_NS, R_NS
    );
    match spec.title.as_deref().filter(|t| !t.is_empty()) {
        Some(t) => {
            let _ = write!(
                out,
                "<c:title><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:t>{}</a:t></a:r></a:p></c:rich></c:tx><c:overlay val=\"0\"/></c:title><c:autoTitleDeleted val=\"0\"/>",
                xml::text(t, true)
            );
        }
        None => out.push_str("<c:autoTitleDeleted val=\"1\"/>"),
    }
    out.push_str("<c:plotArea><c:layout/>");
    let grouping = |standard: &str| if spec.stacked { "stacked".to_string() } else { standard.to_string() };
    let (open, close) = match spec.kind {
        ChartKind::Column | ChartKind::Bar => (
            format!(
                "<c:barChart><c:barDir val=\"{}\"/><c:grouping val=\"{}\"/><c:varyColors val=\"0\"/>",
                if spec.kind == ChartKind::Bar { "bar" } else { "col" },
                grouping("clustered")
            ),
            format!("<c:gapWidth val=\"150\"/>{}<c:axId val=\"1001\"/><c:axId val=\"1002\"/></c:barChart>", if spec.stacked { "<c:overlap val=\"100\"/>" } else { "" }),
        ),
        ChartKind::Line => (
            format!("<c:lineChart><c:grouping val=\"{}\"/><c:varyColors val=\"0\"/>", grouping("standard")),
            "<c:marker val=\"1\"/><c:axId val=\"1001\"/><c:axId val=\"1002\"/></c:lineChart>".to_string(),
        ),
        ChartKind::Area => (
            format!("<c:areaChart><c:grouping val=\"{}\"/><c:varyColors val=\"0\"/>", grouping("standard")),
            "<c:axId val=\"1001\"/><c:axId val=\"1002\"/></c:areaChart>".to_string(),
        ),
        ChartKind::Pie => ("<c:pieChart><c:varyColors val=\"1\"/>".to_string(), "<c:firstSliceAng val=\"0\"/></c:pieChart>".to_string()),
        ChartKind::Scatter => (
            "<c:scatterChart><c:scatterStyle val=\"lineMarker\"/><c:varyColors val=\"0\"/>".to_string(),
            "<c:axId val=\"1001\"/><c:axId val=\"1002\"/></c:scatterChart>".to_string(),
        ),
    };
    out.push_str(&open);
    for (i, (s, d)) in spec.series.iter().zip(&data).enumerate() {
        if spec.kind == ChartKind::Pie && i > 0 {
            break; // A pie shows one series.
        }
        let _ = write!(out, "<c:ser><c:idx val=\"{}\"/><c:order val=\"{}\"/>", i, i);
        match &s.name_ref {
            Some(r) => {
                out.push_str("<c:tx>");
                str_ref(&mut out, r, std::slice::from_ref(&d.name));
                out.push_str("</c:tx>");
            }
            None if !s.name.is_empty() => {
                let _ = write!(out, "<c:tx><c:v>{}</c:v></c:tx>", xml::text(&s.name, true));
            }
            None => {}
        }
        match spec.kind {
            ChartKind::Scatter => out.push_str("<c:spPr><a:ln w=\"19050\"><a:noFill/></a:ln></c:spPr>"),
            ChartKind::Line => out.push_str("<c:marker><c:symbol val=\"none\"/></c:marker>"),
            ChartKind::Column | ChartKind::Bar => out.push_str("<c:invertIfNegative val=\"0\"/>"),
            _ => {}
        }
        if spec.kind == ChartKind::Scatter {
            if let Some(c) = &s.categories {
                out.push_str("<c:xVal>");
                num_ref(&mut out, c, &d.xs);
                out.push_str("</c:xVal>");
            }
            out.push_str("<c:yVal>");
            num_ref(&mut out, &s.values, &d.values);
            out.push_str("</c:yVal><c:smooth val=\"0\"/>");
        } else {
            if let Some(c) = &s.categories {
                out.push_str("<c:cat>");
                str_ref(&mut out, c, &d.labels);
                out.push_str("</c:cat>");
            }
            out.push_str("<c:val>");
            num_ref(&mut out, &s.values, &d.values);
            out.push_str("</c:val>");
            if spec.kind == ChartKind::Line {
                out.push_str("<c:smooth val=\"0\"/>");
            }
        }
        out.push_str("</c:ser>");
    }
    out.push_str(&close);
    match spec.kind {
        ChartKind::Pie => {}
        ChartKind::Bar => {
            cat_axis(&mut out, 1001, 1002, "l");
            val_axis(&mut out, 1002, 1001, "b", true);
        }
        ChartKind::Scatter => {
            val_axis(&mut out, 1001, 1002, "b", false);
            val_axis(&mut out, 1002, 1001, "l", true);
        }
        _ => {
            cat_axis(&mut out, 1001, 1002, "b");
            val_axis(&mut out, 1002, 1001, "l", true);
        }
    }
    out.push_str("</c:plotArea>");
    if spec.legend {
        out.push_str("<c:legend><c:legendPos val=\"r\"/><c:overlay val=\"0\"/></c:legend>");
    }
    let _ = write!(out, "<c:plotVisOnly val=\"1\"/><c:dispBlanksAs val=\"gap\"/></c:chart><c:extLst><c:ext uri=\"{}\"/></c:extLst></c:chartSpace>", MARK);
    out
}

/// A drawing anchor holding the chart related as `rid`.
pub(crate) fn chart_anchor_xml(out: &mut String, p: &crate::model::Picture, id: u32, rid: &str) {
    let emu = |px: f32| (f64::from(px) * EMU_PER_PX).round() as i64;
    let _ = write!(
        out,
        "<xdr:oneCellAnchor><xdr:from><xdr:col>{}</xdr:col><xdr:colOff>{}</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>{}</xdr:rowOff></xdr:from>\
         <xdr:ext cx=\"{}\" cy=\"{}\"/><xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr><xdr:cNvPr id=\"{}\" name=\"{}\" descr=\"{}\"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr>\
         <xdr:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/></xdr:xfrm><a:graphic><a:graphicData uri=\"{}\"><c:chart xmlns:c=\"{}\" r:id=\"{}\"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:oneCellAnchor>",
        p.anchor.0,
        emu(p.offset.0),
        p.anchor.1,
        emu(p.offset.1),
        emu(p.size.0),
        emu(p.size.1),
        id,
        xml::attr(&p.name),
        xml::attr(&p.description),
        C_NS,
        C_NS,
        rid
    );
}

// =================================================================== reading

/// What a chart part shows, and whether PotatoSheet wrote it. `None` when
/// it has nothing PotatoSheet can draw.
pub(crate) fn read_chart(src: &str) -> Option<(ChartSpec, bool)> {
    let mut spec = ChartSpec::default();
    let mut kind: Option<ChartKind> = None;
    let mut in_first_type = false;
    let mut depth_axis = 0usize;
    let mut in_title = false;
    let mut title = String::new();
    let mut auto_title_deleted = false;
    let mut series: Option<ChartSeries> = None;
    let mut slot: Option<&'static str> = None; // tx, cat, val
    let mut in_f = false;
    let mut in_v = false;
    let mut ours = false;
    let mut r = Reader::new(src);
    while let Some(ev) = r.next() {
        match ev {
            Event::Start { name, attrs } => match name.as_str() {
                "barChart" | "bar3DChart" | "lineChart" | "line3DChart" | "areaChart" | "area3DChart" | "pieChart" | "pie3DChart"
                | "doughnutChart" | "ofPieChart" | "scatterChart" => {
                    if kind.is_none() {
                        kind = Some(match name.as_str() {
                            "barChart" | "bar3DChart" => ChartKind::Column,
                            "lineChart" | "line3DChart" => ChartKind::Line,
                            "areaChart" | "area3DChart" => ChartKind::Area,
                            "scatterChart" => ChartKind::Scatter,
                            _ => ChartKind::Pie,
                        });
                        in_first_type = true;
                    }
                }
                "barDir" if in_first_type && get(&attrs, "val") == Some("bar") => kind = Some(ChartKind::Bar),
                "grouping" if in_first_type => spec.stacked = matches!(get(&attrs, "val"), Some("stacked" | "percentStacked")),
                "catAx" | "valAx" | "dateAx" | "serAx" => depth_axis += 1,
                "title" if depth_axis == 0 && series.is_none() => in_title = true,
                "t" if in_title => title.push_str(&r.element_text()),
                "autoTitleDeleted" => auto_title_deleted = get(&attrs, "val").is_none_or(|v| v == "1" || v == "true"),
                "legend" => spec.legend = true,
                "ser" if in_first_type => series = Some(ChartSeries::default()),
                "tx" if series.is_some() => slot = Some("tx"),
                "cat" | "xVal" if series.is_some() => slot = Some("cat"),
                "val" | "yVal" if series.is_some() => slot = Some("val"),
                "f" if slot.is_some() => in_f = true,
                "v" if slot == Some("tx") => in_v = true,
                "ext" if get(&attrs, "uri") == Some(MARK) => ours = true,
                _ => {}
            },
            Event::Text(t) => {
                if let (Some(s), Some(which)) = (series.as_mut(), slot) {
                    if in_f {
                        match which {
                            "tx" => s.name_ref = Some(t.trim().to_string()),
                            "cat" => s.categories = Some(t.trim().to_string()),
                            _ => s.values = t.trim().to_string(),
                        }
                    } else if in_v && which == "tx" && s.name_ref.is_none() {
                        s.name.push_str(&t);
                    } else if in_v || which == "tx" {
                        // Cached name text.
                    }
                }
            }
            Event::End { name } => match name.as_str() {
                "barChart" | "bar3DChart" | "lineChart" | "line3DChart" | "areaChart" | "area3DChart" | "pieChart" | "pie3DChart"
                | "doughnutChart" | "ofPieChart" | "scatterChart" => in_first_type = false,
                "catAx" | "valAx" | "dateAx" | "serAx" => depth_axis = depth_axis.saturating_sub(1),
                "title" => in_title = false,
                "ser" => {
                    if let Some(s) = series.take().filter(|s| !s.values.is_empty()) {
                        spec.series.push(s);
                    }
                }
                "tx" | "cat" | "xVal" | "val" | "yVal" if series.is_some() => slot = None,
                "f" => in_f = false,
                "v" => in_v = false,
                _ => {}
            },
        }
    }
    spec.kind = kind?;
    if spec.series.is_empty() {
        return None;
    }
    let title = title.trim();
    spec.title = if !title.is_empty() {
        Some(title.to_string())
    } else if !auto_title_deleted && spec.series.len() == 1 {
        // Excel titles a one-series chart with the series name.
        spec.series[0].name_ref.clone().map(|_| String::new())
    } else {
        None
    };
    Some((spec, ours))
}

/// Where a drawing anchor sits: (from corner, to corner, size), corners as
/// (col, col offset px, row, row offset px).
pub(crate) type Placement = ((u32, f32, u32, f32), Option<(u32, f32, u32, f32)>, Option<(f32, f32)>);

pub(crate) fn anchor_placement(anchor: &str) -> Option<Placement> {
    let mut from = [0f64; 4];
    let mut to = [0f64; 4];
    let mut has_to = false;
    let mut ext = None;
    let mut corner: Option<bool> = None;
    let mut field: Option<usize> = None;
    let mut seen_anchor = false;
    let mut inside = false;
    for ev in Reader::new(anchor) {
        match ev {
            Event::Start { name, attrs } => match name.as_str() {
                "twoCellAnchor" | "oneCellAnchor" | "absoluteAnchor" => seen_anchor = true,
                "from" => corner = Some(true),
                "to" => {
                    corner = Some(false);
                    has_to = true;
                }
                "col" if corner.is_some() => field = Some(0),
                "colOff" if corner.is_some() => field = Some(1),
                "row" if corner.is_some() => field = Some(2),
                "rowOff" if corner.is_some() => field = Some(3),
                "ext" if ext.is_none() && corner.is_none() && !inside => {
                    let v = |k: &str| get(&attrs, k).and_then(|v| v.parse::<f64>().ok());
                    if let (Some(cx), Some(cy)) = (v("cx"), v("cy")) {
                        ext = Some(((cx / EMU_PER_PX) as f32, (cy / EMU_PER_PX) as f32));
                    }
                }
                "pos" => {
                    let v = |k: &str| get(&attrs, k).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
                    from = [0.0, v("x"), 0.0, v("y")];
                }
                // Inside the object: sizes there are not the anchor's.
                "graphicFrame" | "sp" | "grpSp" | "pic" | "cxnSp" => {
                    corner = None;
                    inside = true;
                }
                _ => {}
            },
            Event::Text(t) => {
                if let (Some(c), Some(f)) = (corner, field) {
                    let v: f64 = t.trim().parse().unwrap_or(0.0);
                    if c { from[f] = v } else { to[f] = v }
                }
            }
            Event::End { name } => match name.as_str() {
                "col" | "colOff" | "row" | "rowOff" => field = None,
                "from" | "to" => corner = None,
                _ => {}
            },
        }
    }
    if !seen_anchor {
        return None;
    }
    let px = |v: f64| (v / EMU_PER_PX) as f32;
    Some((
        (from[0] as u32, px(from[1]), from[2] as u32, px(from[3])),
        has_to.then(|| (to[0] as u32, px(to[1]), to[2] as u32, px(to[3]))),
        ext,
    ))
}

/// The relationship id of the chart in a drawing anchor, if it holds one.
pub(crate) fn anchor_chart_rid(anchor: &str) -> Option<String> {
    Reader::new(anchor).find_map(|ev| match ev {
        Event::Start { name, attrs } if name == "chart" => get(&attrs, "id").map(str::to_string),
        _ => None,
    })
}

/// A preview of another program's chart.
pub(crate) fn preview(spec: ChartSpec, anchor: &str) -> Option<ChartPreview> {
    let (from, to, size) = anchor_placement(anchor)?;
    Some(ChartPreview { spec, from, to, size })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formula::ast::Bounds;
    use crate::model::chart::guess_chart;
    use crate::model::CellInput;

    #[test]
    fn writes_and_reads_back_every_kind() {
        let mut wb = Workbook::new();
        for (r, (a, b)) in [("Month", "Sales"), ("Jan", "5"), ("Feb", "7.5")].iter().enumerate() {
            wb.set_cell("Sheet1", 0, r as u32, CellInput::parse(a)).unwrap();
            wb.set_cell("Sheet1", 1, r as u32, CellInput::parse(b)).unwrap();
        }
        for kind in ChartKind::ALL {
            let mut spec = guess_chart(&wb, "Sheet1", Bounds { c0: 0, r0: 0, c1: 1, r1: 2 }, kind).unwrap();
            spec.title = Some("Sales & more".into());
            let xml = chart_xml(&spec, &wb);
            assert!(crate::io::xlsx_keep::split_top_level(&xml).is_some());
            if kind != ChartKind::Scatter {
                assert!(xml.contains("<c:pt idx=\"1\"><c:v>Feb</c:v></c:pt>"), "{}", xml);
            }
            assert!(xml.contains("<c:pt idx=\"1\"><c:v>7.5</c:v></c:pt>"));
            let (back, ours) = read_chart(&xml).unwrap();
            assert!(ours);
            assert_eq!(back, spec, "{:?}", kind);
        }
    }

    #[test]
    fn reads_excel_charts() {
        let src = r#"<c:chartSpace xmlns:c="c" xmlns:a="a"><c:chart><c:autoTitleDeleted val="0"/><c:plotArea>
            <c:barChart><c:barDir val="bar"/><c:grouping val="stacked"/>
            <c:ser><c:idx val="0"/><c:tx><c:strRef><c:f>Data!$B$1</c:f><c:strCache><c:pt idx="0"><c:v>Sales</c:v></c:pt></c:strCache></c:strRef></c:tx>
            <c:cat><c:strRef><c:f>Data!$A$2:$A$4</c:f></c:strRef></c:cat><c:val><c:numRef><c:f>Data!$B$2:$B$4</c:f></c:numRef></c:val></c:ser>
            </c:barChart><c:lineChart><c:ser><c:val><c:numRef><c:f>Data!$C$2:$C$4</c:f></c:numRef></c:val></c:ser></c:lineChart>
            <c:catAx><c:title><c:tx><c:rich><a:p><a:r><a:t>Axis</a:t></a:r></a:p></c:rich></c:tx></c:title></c:catAx></c:plotArea></c:chart></c:chartSpace>"#;
        let (spec, ours) = read_chart(src).unwrap();
        assert!(!ours);
        assert_eq!(spec.kind, ChartKind::Bar);
        assert!(spec.stacked);
        assert_eq!(spec.series.len(), 1, "series of the first chart type");
        assert_eq!(spec.series[0].name_ref.as_deref(), Some("Data!$B$1"));
        assert_eq!(spec.series[0].values, "Data!$B$2:$B$4");
        assert_eq!(spec.title.as_deref(), Some(""), "titled by its one series; axis titles are not the chart's");
        assert!(read_chart("<c:chartSpace><c:chart><c:plotArea/></c:chart></c:chartSpace>").is_none());
    }

    #[test]
    fn anchor_positions() {
        let a = r#"<xdr:twoCellAnchor><xdr:from><xdr:col>3</xdr:col><xdr:colOff>95250</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from>
            <xdr:to><xdr:col>10</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>16</xdr:row><xdr:rowOff>9525</xdr:rowOff></xdr:to>
            <xdr:graphicFrame><xdr:xfrm><a:ext cx="1" cy="1"/></xdr:xfrm><c:chart r:id="rId4"/></xdr:graphicFrame></xdr:twoCellAnchor>"#;
        let (from, to, ext) = anchor_placement(a).unwrap();
        assert_eq!(from, (3, 10.0, 1, 0.0));
        assert_eq!(to, Some((10, 0.0, 16, 1.0)));
        assert_eq!(ext, None, "the frame's own size is not the anchor's");
        assert_eq!(anchor_chart_rid(a).as_deref(), Some("rId4"));
    }
}
