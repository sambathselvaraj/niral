//! Whole files, from RDL to what is printed.

use reporter_engine::display::Prim;
use reporter_engine::model::{ItemKind, Options, Prop, Report, Source};
use reporter_engine::text::Fonts;
use reporter_engine::value::{DataTable, Value};
use reporter_engine::{Input, ParamValue};
use reporter_rdl::{ImportError, Imported, Note, SharedDataset, import};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

fn fixture(name: &str) -> String {
    let path = format!("{}/../../fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

fn sales() -> DataTable {
    let json: serde_json::Value = serde_json::from_str(&fixture("grouped.data.json")).unwrap();
    DataTable::from_json(&json["Sales"]).unwrap()
}

fn input(fonts: &Fonts) -> Input<'_> {
    let params = BTreeMap::from([
        (
            "From".into(),
            ParamValue::One(Value::Date(chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap())),
        ),
        ("Region".into(), ParamValue::Many(vec![Value::Text("North".into())])),
    ]);
    Input {
        data: HashMap::from([("Sales".to_string(), sales())]),
        params,
        assets: HashMap::new(),
        fonts,
        user: Default::default(),
        run_at: "2026-03-05T09:30:00Z".parse().unwrap(),
        control: Arc::default(),
        library: None,
    }
}

#[test]
fn reports_inside_the_report() {
    let inner = |extra: &str| {
        format!(
            "<Subreport Name=\"Sub\"><ReportName>/Shop/One order.rdl</ReportName>{extra}</Subreport>"
        )
    };
    let given = inner(
        "<Parameters><Parameter Name=\"Id\"><Value>=Fields!A.Value + 1</Value></Parameter>\
         <Parameter Name=\"Kind\"><Value>all</Value></Parameter>\
         <Parameter Name=\"None\" />\
         <Parameter Name=\"Maybe\"><Value>1</Value><Omit>=True</Omit></Parameter>\
         <Parameter Name=\"Bad\"><Value>=Nonsense(1)</Value></Parameter></Parameters>\
         <NoRowsMessage>nothing</NoRowsMessage>",
    );
    let imported = small(&given, DATA);
    let [sub] = imported.report.subreports()[..] else { panic!() };
    assert_eq!(sub.report, "");
    let values: Vec<_> = sub.parameters.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let [bad, id, kind, none] = values[..] else { panic!("{values:?}") };
    assert!(bad.0 == "Bad" && bad.1.contains("not_converted"), "{bad:?}");
    assert!(id.0 == "Id" && id.1 == "=(fields[\"a\"] ?? 0) + 1", "{id:?}");
    assert_eq!((kind, none), (("Kind", "all"), ("None", "=()")));
    for message in ["the report \"One order\". Import", "can leave out", "was not converted"] {
        assert!(has(&imported.notes, true, message), "{message}");
    }
    assert!(has(&imported.notes, false, "has no data"));
    let chosen = given.replace("/Shop/One order.rdl", "=Fields!A.Value");
    assert!(has(&small(&chosen, DATA).notes, true, "chosen by an expression"));
}

/// Written as a script and made again, the report must be exactly the same.
fn same_as_script(report: &Report) {
    let script = reporter_engine::script::write(report);
    let fonts = Fonts::bundled();
    let input = input(&fonts);
    let declared = reporter_engine::declare(&script, &report.name, input.run_at, &input.control);
    let made = reporter_engine::design(&declared.unwrap(), input).unwrap();
    assert_eq!(&made, report, "{script}");
}

/// The text on each page.
fn pages(report: &Report) -> Vec<String> {
    let (list, warnings) = reporter_engine::layout(report, input(&Fonts::bundled())).unwrap();
    assert_eq!(warnings.len(), 0, "{warnings:?}");
    let page_text = |page: &reporter_engine::display::Page| {
        let mut lines = Vec::new();
        for prim in &page.prims {
            // A chart is a group of drawings.
            prim.each(&mut |p| {
                if let Prim::Text { text, line, .. } = p {
                    lines.push(text.line_text(*line).to_owned());
                }
            });
        }
        lines.join("|")
    };
    list.pages.iter().map(page_text).collect()
}

/// A report around some elements of RDL.
fn small(items: &str, more: &str) -> Imported {
    let rdl = format!(
        r#"<Report xmlns="http://schemas.microsoft.com/sqlserver/reporting/2010/01/reportdefinition"
             xmlns:rd="http://schemas.microsoft.com/SQLServer/reporting/reportdesigner">
           <ReportSections><ReportSection><Body><ReportItems>{items}</ReportItems>
           <Height>5in</Height></Body><Width>6in</Width><Page /></ReportSection></ReportSections>{more}</Report>"#
    );
    import(rdl.as_bytes(), "Small", &[]).unwrap()
}

const DATA: &str = r#"<DataSets><DataSet Name="D"><Fields>
    <Field Name="A"><DataField>a</DataField><rd:TypeName>System.Int32</rd:TypeName></Field>
    </Fields><Query><DataSourceName>S</DataSourceName><CommandText>SELECT a FROM t</CommandText></Query>
    </DataSet></DataSets>"#;

/// A table of one cell with one group, and `extra` put into the table and the group.
fn table(cell: &str, in_table: &str, in_group: &str) -> String {
    format!(
        r#"<Tablix Name="T"><TablixBody><TablixColumns><TablixColumn><Width>2in</Width></TablixColumn>
        </TablixColumns><TablixRows><TablixRow><Height>0.2in</Height><TablixCells><TablixCell>
        <CellContents>{cell}</CellContents></TablixCell></TablixCells></TablixRow></TablixRows></TablixBody>
        <TablixColumnHierarchy><TablixMembers><TablixMember /></TablixMembers></TablixColumnHierarchy>
        <TablixRowHierarchy><TablixMembers><TablixMember><Group Name="G"><GroupExpressions>
        <GroupExpression>=Fields!A.Value</GroupExpression></GroupExpressions>{in_group}</Group>
        </TablixMember></TablixMembers></TablixRowHierarchy>{in_table}
        <Top>0in</Top><Left>0in</Left><Height>0.2in</Height><Width>2in</Width></Tablix>"#
    )
}

fn text_box(name: &str, value: &str, extra: &str) -> String {
    format!(
        r#"<Textbox Name="{name}"><Paragraphs><Paragraph><TextRuns><TextRun><Value>{value}</Value>
        </TextRun></TextRuns></Paragraph></Paragraphs>{extra}<Height>0.2in</Height><Width>2in</Width></Textbox>"#
    )
}

fn problems(report: &Report) -> String {
    let problems = reporter_engine::check(report, &Fonts::bundled());
    problems.iter().map(|p| format!("{}: {}\n", p.component, p.message)).collect()
}

fn has(notes: &[Note], must_fix: bool, text: &str) -> bool {
    notes.iter().any(|n| n.must_fix == must_fix && n.message.contains(text))
}

#[test]
fn grouped_table() {
    let imported = import(fixture("rdl/sales.rdl").as_bytes(), "Sales", &[]).unwrap();
    let report = &imported.report;
    assert_eq!(problems(report), "");
    same_as_script(report);
    let notes: Vec<_> = imported.notes.iter().map(|n| (n.must_fix, n.items.join(", "))).collect();
    assert_eq!(notes, [(false, "From".into()), (false, "D4 (in Tablix1)".into())]);

    let Some(Source::Query { sql, .. }) = &report.datasets[0].source else { panic!() };
    assert!(sql.contains("-- not @From here"), "{sql}");
    assert!(sql.ends_with("sold >= :From AND region IN (:Region)"), "{sql}");
    assert!(report.parameters[1].multi);
    assert!(
        matches!(&report.parameters[1].options, Some(Options::List { items }) if items.len() == 4)
    );

    // The sums, worked out here in another way.
    let (table, mut north, mut all) = (sales(), 0.0, 0.0);
    for row in table.rows() {
        let number = |v: &Value| v.as_decimal().unwrap().to_string().parse::<f64>().unwrap();
        let amount = number(&row[3]) * number(&row[4]);
        all += amount;
        if row[0] == Value::Text("North".into()) {
            north += amount;
        }
    }
    let pages = pages(report);
    let text = pages.join("|");
    assert_eq!(pages.len(), 4);
    assert!(pages.iter().all(|p| p.contains("Date|Product|Qty|Amount|Share")), "repeated header");
    assert!(pages[0].contains("From January 1, 2026|Regions: North"), "{}", pages[0]);
    assert!(pages[3].contains("Page 4 of 4"));
    for expected in [north, all] {
        let plain = format!("${expected:.2}");
        assert!(text.replace(',', "").contains(&plain), "{plain}");
    }
    assert!(text.contains(&format!("{:.1}%", north / all * 100.0)));
    assert!(text.contains("North (48 orders)"));
}

#[test]
fn matrix_and_chart_of_2008() {
    let file = fixture("rdl/matrix.rdl");
    assert_eq!(reporter_rdl::inner_reports(file.as_bytes()), ["Other"]);
    let known = HashMap::from([("other".to_owned(), "an id".to_owned())]);
    let mut imported = reporter_rdl::import_with(file.as_bytes(), "Matrix", &[], &known).unwrap();
    assert_eq!(problems(&imported.report), "");
    same_as_script(&imported.report);
    assert!(has(&imported.notes, false, "the report \"Other\", which is found by its name"));
    assert_eq!(imported.report.subreports()[0].report, "an id");
    imported.report.body.items.retain(|i| !i.shows_reports());
    assert!(has(&imported.notes, false, "stored procedure"));
    assert_eq!(imported.data_sources[0].name, "Shared1");
    let Some(Source::Query { sql, .. }) = &imported.report.datasets[0].source else { panic!() };
    assert_eq!(sql, "EXEC dbo.GetSales");
    let text = pages(&imported.report);
    // The region that sold most comes first, on pages of its own.
    assert!(text[0].contains("Region / Product") && text[0].contains("Jan|Feb|Mar"), "{}", text[0]);
    assert!(text[0].contains("North") && !text[3].contains("North"));
    // Totals of the region, across the pages its columns need.
    assert!(text[2].contains("534") && text[2].contains("|1150"), "{}", text[2]);
    assert!(text[0].contains("Units by product"));
}

#[test]
fn passwords_stay_in_the_file() {
    for name in ["rdl/sales.rdl", "rdl/matrix.rdl"] {
        let imported = import(fixture(name).as_bytes(), "R", &[]).unwrap();
        let out = serde_json::to_string(&imported).unwrap();
        assert!(!out.contains("do-not-show") && !out.contains("Initial Catalog"), "{name}");
    }
}

/// Without these rules the report would show other rows than it should.
#[test]
fn what_would_show_wrong_data_blocks_the_report() {
    let filter = |operator: &str| {
        format!(
            "<Filters><Filter><FilterExpression>=Fields!A.Value</FilterExpression><Operator>{operator}\
             </Operator><FilterValues><FilterValue DataType=\"Integer\">1</FilterValue></FilterValues>\
             </Filter></Filters>"
        )
    };
    let cell = text_box("B", "=Fields!A.Value", "");
    let good = small(&table(&cell, &filter("Equal"), ""), DATA);
    assert_eq!(problems(&good.report), "");
    let ItemKind::Tablix(t) = &good.report.body.items[0].kind else { panic!() };
    assert_eq!(t.filter.as_deref(), Some("(fields[\"a\"] ?? 0) == 1"));

    let hidden = "<Visibility><Hidden>=Code.Secret()</Hidden></Visibility>";
    for (items, more) in [
        (table(&cell, &filter("Near"), ""), DATA.to_owned()),
        (table(&cell, "", &filter("Near")), DATA.to_owned()),
        // What is left depends on the order.
        (
            table(&cell, "", &filter("TopN").replace("</Filters>", &filter("Equal")[9..])),
            DATA.to_owned(),
        ),
        (table(&text_box("B", "x", hidden), "", ""), DATA.to_owned()),
        (text_box("B", "x", hidden), DATA.to_owned()),
        (
            table(&cell, "", "").replace("=Fields!A.Value</Group", "=Code.Of(1)</Group"),
            DATA.to_owned(),
        ),
        (table(&cell, "", ""), DATA.replace("</Query>", &format!("</Query>{}", filter("TopN")))),
    ] {
        let imported = small(&items, &more);
        let found = problems(&imported.report);
        assert!(found.contains("there is no function \"not_converted\""), "{items}\n{found}");
        assert!(imported.notes[0].must_fix && imported.notes[0].original.is_some());
    }
}

#[test]
fn queries_that_cannot_run_as_they_are() {
    let with = |command: &str, parameters: &str| {
        let data = DATA.replace(
            "<CommandText>SELECT a FROM t</CommandText>",
            &format!("<QueryParameters>{parameters}</QueryParameters><CommandText>{command}</CommandText>"),
        );
        let parameter = r#"<ReportParameters><ReportParameter Name="P"><DataType>String</DataType>
            <Prompt>P</Prompt></ReportParameter></ReportParameters>"#;
        let imported = small("", &format!("{data}{parameter}"));
        let Some(Source::Query { sql, .. }) = &imported.report.datasets[0].source else { panic!() };
        (sql.clone(), imported.notes)
    };
    // The name of a report parameter, but with another value.
    let (sql, notes) = with(
        "SELECT @P",
        "<QueryParameter Name=\"@P\"><Value>=Parameters!P.Value &amp; \"%\"</Value></QueryParameter>",
    );
    assert_eq!(sql, "SELECT :not_converted_P");
    assert!(has(&notes, true, "not simply a parameter"));
    let (sql, notes) = with("=\"SELECT \" &amp; Parameters!P.Value", "");
    assert!(sql.lines().all(|l| l.is_empty() || l.starts_with("--")), "{sql}");
    assert!(has(&notes, true, "put together by an expression"));
}

#[test]
fn filter_of_a_dataset() {
    let filter = "</Query><Filters><Filter><FilterExpression>=Fields!A.Value</FilterExpression>\
        <Operator>In</Operator><FilterValues><FilterValue DataType=\"Integer\">1</FilterValue>\
        <FilterValue>=Parameters!Ids.Value</FilterValue></FilterValues></Filter></Filters>";
    let parameter = r#"<ReportParameters><ReportParameter Name="Ids"><DataType>Integer</DataType>
        <Prompt>Ids</Prompt><MultiValue>true</MultiValue></ReportParameter></ReportParameters>"#;
    let imported = small(
        &table(&text_box("B", "=Fields!A.Value", ""), "", ""),
        &(DATA.replace("</Query>", filter) + parameter),
    );
    assert_eq!(problems(&imported.report), "");
    let rows = [Some(1), Some(2), Some(3), None].map(|v| vec![v.map_or(Value::Null, Value::Int)]);
    let column = |name: &str| reporter_engine::value::Column {
        name: name.into(),
        data_type: reporter_engine::model::DataType::Integer,
    };
    let table = DataTable::new(vec![column("a")], rows.into()).unwrap();
    let kept = reporter_engine::prepare_dataset(
        &imported.report,
        &imported.report.datasets[0],
        table,
        BTreeMap::from([("Ids".into(), ParamValue::Many(vec![Value::Int(3)]))]),
        Default::default(),
        "2026-03-05T09:30:00Z".parse().unwrap(),
        Arc::default(),
    )
    .unwrap();
    assert_eq!(kept.rows(), [vec![Value::Int(1)], vec![Value::Int(3)]]);
}

#[test]
fn looks_and_places() {
    let styled = r#"<Textbox Name="B"><Paragraphs><Paragraph><TextRuns><TextRun><Value>=Code.X()</Value>
        <Style><FontFamily>Wingdings</FontFamily><FontSize>12pt</FontSize>
        <FontWeight>=IIf(1 = 1, "Bold", "Normal")</FontWeight><Color>Tomato</Color></Style></TextRun></TextRuns>
        <Style><TextAlign>Center</TextAlign></Style></Paragraph></Paragraphs><Top>1in</Top><Left>1cm</Left>
        <Height>10mm</Height><Width>72pt</Width><Visibility><Hidden>=1 = 2</Hidden></Visibility>
        <Style><Border><Style>Solid</Style><Width>2pt</Width></Border><TopBorder><Style>None</Style></TopBorder>
        <BackgroundColor>Transparent</BackgroundColor></Style></Textbox>
        <Line Name="L"><Top>2in</Top><Left>0in</Left><Height>-1in</Height><Width>1in</Width></Line>"#;
    let imported = small(styled, "");
    assert_eq!(problems(&imported.report), "");
    let [item, line] = &imported.report.body.items[..] else { panic!() };
    let at = |i: &reporter_engine::model::Item| [i.x.0, i.y.0, i.width.0, i.height.0];
    assert_eq!(at(item), [10_000, 25_400, 25_400, 10_000]);
    assert_eq!(at(line), [0, 25_400, 25_400, 25_400]);
    let json = serde_json::to_value(item).unwrap();
    assert_eq!(json["visible"], "=!(1 == 2)");
    assert_eq!(json["text"], "⚠ =Code.X()");
    let style = &json["style"];
    assert_eq!(style["bold"], "=if 1 == 1 { true } else { false }");
    assert_eq!((&style["color"], &style["align"]), (&"#ff6347".into(), &"center".into()));
    assert_eq!(style["border"]["top"], serde_json::Value::Null);
    assert_eq!(style["border"]["left"]["width"], 706);
    assert_eq!(style["background"], serde_json::Value::Null);
    assert!(has(&imported.notes, false, "its own font"));
    assert!(has(&imported.notes, true, "own code"));
    // Letter size without margins, unless the file says otherwise.
    assert_eq!(imported.report.page.width.0, 215_900);
}

#[test]
fn hidden_parameters_and_choices_are_pointed_out() {
    let more = r#"<ReportParameters>
        <ReportParameter Name="Tenant"><DataType>Integer</DataType><Hidden>true</Hidden><Prompt>T</Prompt>
          <DefaultValue><Values><Value>5</Value></Values></DefaultValue></ReportParameter>
        <ReportParameter Name="Day"><DataType>DateTime</DataType><Nullable>true</Nullable><Prompt>Day</Prompt>
          <DefaultValue><Values><Value>1/31/2026 12:00:00 AM</Value></Values></DefaultValue></ReportParameter>
        <ReportParameter Name="A"><DataType>Integer</DataType><Prompt>A</Prompt><ValidValues><DataSetReference>
          <DataSetName>D</DataSetName><ValueField>A</ValueField><LabelField>A</LabelField></DataSetReference>
          </ValidValues></ReportParameter></ReportParameters>"#;
    let imported = small("", &format!("{DATA}{more}"));
    let [tenant, day, a] = &imported.report.parameters[..] else { panic!() };
    assert!(tenant.hidden && !day.hidden && !a.hidden);
    assert_eq!((&tenant.default, tenant.required), (&Some(5.into()), true));
    assert_eq!((&day.default, day.required), (&Some("2026-01-31".into()), false));
    assert!(matches!(&a.options, Some(Options::Dataset { value, .. }) if value == "a"));
}

#[test]
fn parameters_that_depend_on_others() {
    let parameter = |name: &str, rest: &str| {
        format!(
            r#"<ReportParameter Name="{name}"><DataType>Integer</DataType>{rest}</ReportParameter>"#
        )
    };
    let from = "<DataSetReference><DataSetName>D</DataSetName><ValueField>A</ValueField></DataSetReference>";
    let both = format!(
        "<Prompt>P</Prompt><DefaultValue>{from}</DefaultValue><ValidValues>{from}</ValidValues>"
    );
    let data = DATA.replace(
        "</CommandText>",
        "</CommandText><QueryParameters><QueryParameter Name=\"@c\">
            <Value>=Parameters!Country.Value</Value></QueryParameter></QueryParameters>",
    );
    assert_ne!(data, DATA);
    let more = format!(
        "{data}<ReportParameters>{}{}{}</ReportParameters>",
        parameter("Early", &both),
        parameter("Country", "<Hidden>true</Hidden>"),
        parameter("City", &both),
    );
    let imported = small("", &more);
    let [early, country, city] = &imported.report.parameters[..] else { panic!() };
    assert!(matches!(&city.options, Some(Options::Dataset { value, .. }) if value == "a"));
    assert_eq!(city.default_from.as_ref().unwrap().dataset, "D");
    // SSRS does not allow that either.
    assert_eq!((&early.options, &early.default_from), (&None, &None));
    assert!(has(&imported.notes, true, "uses Country, which is not asked before"));
    assert!(country.hidden && has(&imported.notes, true, "no value to start with"));
}

#[test]
fn other_files_are_refused() {
    let error = |text: &str| import(text.as_bytes(), "X", &[]).unwrap_err();
    assert!(matches!(error("not xml"), ImportError::Xml(_)));
    assert!(matches!(error("<html />"), ImportError::NotAReport));
    let old = r#"<Report xmlns="http://schemas.microsoft.com/sqlserver/reporting/2005/01/reportdefinition" />"#;
    assert!(matches!(error(old), ImportError::TooOld));
    let entities =
        r#"<!DOCTYPE r [<!ENTITY a "aaaa"><!ENTITY b SYSTEM "file:///etc/passwd">]><r>&a;</r>"#;
    assert!(matches!(error(entities), ImportError::Xml(_)));
}

/// Nothing in a file may bring the program down.
#[test]
fn strange_files() {
    let deep = format!(
        "{}{}",
        "<Rectangle Name=\"R\"><ReportItems>".repeat(100),
        "</ReportItems></Rectangle>".repeat(100)
    );
    let imported = small(&deep, "");
    assert!(has(&imported.notes, true, "nested too deeply"));
    let members = format!(
        "{}{}",
        "<TablixMember><TablixMembers>".repeat(100),
        "</TablixMembers></TablixMember>".repeat(100)
    );
    small(&table("", "", "").replace("<TablixMember />", &members), DATA);
    small(
        "<Tablix /><Chart /><Image /><Textbox /><Line /><Subreport />",
        "<DataSets><DataSet /></DataSets>",
    );
    small(
        "<Tablix><DataSetName>None</DataSetName></Tablix>",
        "<ReportParameters><ReportParameter /></ReportParameters>",
    );
    // Deep enough to use up the memory of a thread if anything follows it all the way.
    let nested =
        |open: &str, close: &str| format!("{}{}", open.repeat(100_000), close.repeat(100_000));
    let members = nested("<TablixMember><TablixMembers>", "</TablixMembers></TablixMember>");
    for items in [
        table("", "", "").replace("<TablixMember />", &members),
        nested("<Rectangle><ReportItems>", "</ReportItems></Rectangle>"),
        nested("<a>", "</a>"),
    ] {
        let rdl = format!(
            "<Report xmlns=\"http://schemas.microsoft.com/sqlserver/reporting/2008/01/reportdefinition\">\
             <Body><ReportItems>{items}</ReportItems></Body>{DATA}</Report>"
        );
        assert!(matches!(
            import(rdl.replace("rd:", "").as_bytes(), "Deep", &[]),
            Err(ImportError::TooDeep)
        ));
    }
    let whole = fixture("rdl/sales.rdl");
    for value in ["", "=", "=(", "é", "=\"", "-1in", "99999999999in", "=Fields!qty", "0"] {
        let broken = whole
            .replace("=Fields!region.Value", value)
            .replace("0.25in", value)
            .replace("<Width>2in</Width>", &format!("<Width>{value}</Width>"));
        let imported = import(broken.as_bytes(), "Broken", &[]).unwrap();
        reporter_engine::check(&imported.report, &Fonts::bundled());
    }
}

#[test]
fn other_encodings() {
    let text = fixture("rdl/sales.rdl");
    let plain = import(text.as_bytes(), "Sales", &[]).unwrap().report;
    let wide = |bytes: fn(u16) -> [u8; 2]| -> Vec<u8> {
        std::iter::once(0xfeff).chain(text.encode_utf16()).flat_map(bytes).collect()
    };
    for file in [wide(u16::to_le_bytes), wide(u16::to_be_bytes), format!("\u{feff}{text}").into()] {
        assert_eq!(import(&file, "Sales", &[]).unwrap().report, plain);
    }
    assert!(matches!(import(b"<Report>\xe9</Report>", "X", &[]), Err(ImportError::Xml(_))));
}

/// The time grows with the size of the file, not with its square.
#[test]
fn many_components() {
    let one = text_box("Same", "=Code.X()", "<Visibility><ToggleItem>A</ToggleItem></Visibility>");
    let start = std::time::Instant::now();
    let imported = small(&one.repeat(30_000), "");
    assert_eq!(imported.report.body.items.len(), 30_000);
    assert_eq!(imported.report.body.items[29_999].name, "Same_30000");
    assert_eq!(imported.notes[0].items.len(), 30_000);
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

/// What Report Builder writes for "add a parent group": the group has a column of its own, so
/// the row of headings has a header too, and the mark for repeating is not on its last level.
#[test]
fn headings_beside_a_column_of_groups_repeat() {
    let cell = |b: String| format!("<TablixCell><CellContents>{b}</CellContents></TablixCell>");
    let row = |cells: String| {
        format!("<TablixRow><Height>0.3in</Height><TablixCells>{cells}</TablixCells></TablixRow>")
    };
    let header = |b: String| {
        format!("<TablixHeader><Size>1in</Size><CellContents>{b}</CellContents></TablixHeader>")
    };
    let title = |s: &str| text_box(&s.replace(' ', ""), s, "");
    let group = |name: &str, field: &str, inside: &str| {
        let by = format!("=Fields!{field}.Value");
        format!(
            "<TablixMember><Group Name=\"{name}\"><GroupExpressions><GroupExpression>{by}\
             </GroupExpression></GroupExpressions></Group>{}{inside}</TablixMember>",
            header(text_box(&format!("Of{name}"), &by, ""))
        )
    };
    let detail =
        "<TablixMembers><TablixMember><Group Name=\"Details\" /></TablixMember></TablixMembers>";
    let repeat = "<KeepWithGroup>After</KeepWithGroup><RepeatOnNewPage>true</RepeatOnNewPage>";
    let fields = ["region", "product", "qty"]
        .map(|f| format!("<Field Name=\"{f}\"><DataField>{f}</DataField></Field>"));
    let data = format!(
        "<DataSets><DataSet Name=\"Sales\"><Fields>{}</Fields><Query><DataSourceName>S</DataSourceName>\
         <CommandText>x</CommandText></Query></DataSet></DataSets>",
        fields.concat()
    );
    let one = format!(
        "<TablixMember>{}<TablixMembers><TablixMember /></TablixMembers>{repeat}</TablixMember>",
        header(title("Region title"))
    );
    let two = format!(
        "<TablixMember>{}<TablixMembers><TablixMember>{}<TablixMembers><TablixMember /></TablixMembers>\
         </TablixMember></TablixMembers>{repeat}</TablixMember>",
        header(title("Region title")),
        header(title("Product title"))
    );
    let inner = group("Product", "product", detail);
    let both = group("Region", "region", &format!("<TablixMembers>{inner}</TablixMembers>"));
    for (headings, groups, titles) in [
        (one, group("Region", "region", detail), vec!["Region title", "Quantity title"]),
        (two, both, vec!["Region title", "Product title", "Quantity title"]),
    ] {
        let table = format!(
            "<Tablix Name=\"T\"><TablixBody><TablixColumns><TablixColumn><Width>1in</Width></TablixColumn>\
             </TablixColumns><TablixRows>{}{}</TablixRows></TablixBody><TablixColumnHierarchy><TablixMembers>\
             <TablixMember /></TablixMembers></TablixColumnHierarchy><TablixRowHierarchy><TablixMembers>\
             {headings}{groups}</TablixMembers></TablixRowHierarchy></Tablix>",
            row(cell(title("Quantity title"))),
            row(cell(text_box("Q", "=Fields!qty.Value", "")))
        );
        let imported = small(&table, &data);
        assert_eq!(problems(&imported.report), "");
        let pages = pages(&imported.report);
        assert!(pages.len() > 3);
        for (n, page) in pages.iter().enumerate() {
            for title in &titles {
                assert_eq!(page.matches(title).count(), 1, "{title} on page {n}: {page}");
            }
        }
    }
}

#[test]
fn whatever_is_left_out_is_listed() {
    let extras = r#"<ActionInfo><Actions><Action><Hyperlink>http://x</Hyperlink></Action></Actions></ActionInfo>
        <UserSort><SortExpression>=1</SortExpression></UserSort><DocumentMapLabel>=1</DocumentMapLabel>
        <CanShrink>false</CanShrink><CanGrow>false</CanGrow><ZIndex>5</ZIndex>
        <Style><LineHeight>20pt</LineHeight><TextEffect>Default</TextEffect></Style>"#;
    let items = format!(
        "{}{}{}",
        text_box("Front", "a", extras),
        text_box("Back", "b", "<CanGrow>true</CanGrow>"),
        table(
            &text_box("Cell", "c", "<CanGrow>true</CanGrow><ToolTip>t</ToolTip>"),
            "<Style><BackgroundColor>Red</BackgroundColor></Style><FutureThing>1</FutureThing>",
            "",
        )
    );
    let more = r#"<Variables><Variable Name="V"><Value>1</Value></Variable></Variables>
        <rd:ReportUnitType>Inch</rd:ReportUnitType>"#;
    let imported = small(&items, &format!("{DATA}{more}"));
    let mut found: Vec<_> =
        imported.notes.iter().map(|n| (n.items.join(", "), &*n.message)).collect();
    found.sort();
    let starts = [
        ("", "Variables were left out"),
        ("Cell (in T)", "The text shown under the mouse"),
        ("Front", "\"LineHeight\" was left out"),
        ("Front", "A link, or a jump"),
        ("Front", "Its entry in the document map"),
        ("Front", "SSRS cuts off text"),
        ("Front", "Sorting with a click"),
        ("T", "\"FutureThing\" was left out"),
        ("T", "The background or border of the whole table"),
    ];
    assert_eq!(found.len(), starts.len(), "{found:#?}");
    for ((item, message), (name, start)) in found.iter().zip(starts) {
        assert!(
            item == name && message.starts_with(start),
            "{item}: {message}, not {name}: {start}"
        );
    }
    // The box with the higher number is drawn last.
    let names: Vec<_> = imported.report.body.items.iter().map(|i| &*i.name).collect();
    assert_eq!(names, ["Back", "T", "Front"]);
}

#[test]
fn filters_that_empty_values_can_pass() {
    let filter = |operator: &str, value: &str| {
        let filter = format!(
            "<Filters><Filter><FilterExpression>=Fields!A.Value</FilterExpression><Operator>{operator}\
             </Operator><FilterValues><FilterValue DataType=\"Integer\">{value}</FilterValue></FilterValues>\
             </Filter></Filters>"
        );
        let imported = small(&table(&text_box("B", "x", ""), &filter, ""), DATA);
        has(&imported.notes, false, "rows through that have no value")
    };
    assert!(filter("Equal", "0") && filter("GreaterThanOrEqual", "=0"));
    assert!(!filter("Equal", "1") && !filter("GreaterThan", "0"));
}

#[test]
fn filters_of_groups_and_the_largest() {
    let filter = |expression: &str, operator: &str, kind: &str, value: &str| {
        format!(
            "<Filter><FilterExpression>{expression}</FilterExpression><Operator>{operator}</Operator>\
             <FilterValues><FilterValue{kind}>{value}</FilterValue></FilterValues></Filter>"
        )
    };
    let parameter = "<ReportParameters><ReportParameter Name=\"N\"><DataType>Integer</DataType>\
        <Prompt>N</Prompt></ReportParameter></ReportParameters>";
    let convert = |in_table: &str, in_group: &str| {
        let cell = text_box("B", "=Fields!A.Value", "");
        let [in_table, in_group] = [in_table, in_group]
            .map(|f| format!("<Filters>{f}</Filters>").replace("<Filters></Filters>", ""));
        let imported = small(&table(&cell, &in_table, &in_group), &format!("{DATA}{parameter}"));
        assert_eq!(problems(&imported.report), "");
        let ItemKind::Tablix(t) = imported.report.body.items[0].kind.clone() else { panic!() };
        (t, imported.notes)
    };
    let sum = "=Sum(Fields!A.Value)";
    let integer = " DataType=\"Integer\"";

    let both =
        filter(sum, "GreaterThan", integer, "3") + filter(sum, "TopN", integer, "10").as_str();
    let group = convert("", &both).0.row_groups[0].group.clone().unwrap();
    assert_eq!(group.filter.as_deref(), Some("(sum(fields[\"a\"]) ?? 0) > 3"));
    let top = group.top.unwrap();
    assert_eq!((top.by.as_str(), top.count), ("sum(fields[\"a\"])", Prop::Literal(10.0)));
    assert!(!top.percent && !top.smallest);

    let lowest = filter("=Fields!A.Value", "BottomPercent", "", "=Parameters!N.Value");
    let (t, _) = convert(&lowest, "");
    let top = t.top.unwrap();
    assert_eq!(top.by, "fields[\"a\"]");
    assert_eq!(top.count, Prop::Expr("=(params[\"N\"] ?? 0)".into()));
    assert!(t.filter.is_none() && top.percent && top.smallest);

    let (t, notes) = convert(&filter("=Fields!A.Value", "Like", "", "1*"), "");
    assert_eq!(t.filter.as_deref(), Some("like(text((fields[\"a\"] ?? \"\")), \"1*\")"));
    assert!(has(&notes, false, "capital letters"));

    // The groups of a chart have filters too.
    let chart = |path: &str| {
        let group = format!("{path}\"><GroupExpressions>");
        let rdl = fixture("rdl/matrix.rdl").replace(
            &group,
            &format!(
                "{path}\"><Filters>{}{}</Filters><GroupExpressions>",
                filter("=Count(Fields!qty.Value)", "GreaterThan", integer, "0"),
                filter("=Sum(Fields!qty.Value)", "TopPercent", integer, "50")
            ),
        );
        import(rdl.as_bytes(), "Chart", &[]).unwrap()
    };
    let imported = chart("Chart1_Category");
    let found = imported.report.body.items.iter().find_map(|i| match &i.kind {
        ItemKind::Chart(c) => Some(c),
        _ => None,
    });
    let found = found.unwrap();
    assert!(found.category_filter.as_ref().unwrap().starts_with("count("), "{found:?}");
    assert!(found.top.as_ref().unwrap().percent);
    assert!(has(&chart("Chart1_Series").notes, true, "series have a filter"));
}

/// A dataset file as Report Builder writes it, with `more` after the query.
fn shared(name: &str, more: &str) -> SharedDataset {
    let file = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
        <SharedDataSet xmlns:rd="http://schemas.microsoft.com/SQLServer/reporting/reportdesigner"
          xmlns="http://schemas.microsoft.com/sqlserver/reporting/2010/01/shareddatasetdefinition">
        <DataSet Name=""><Query><DataSourceReference>/Sources/Shop</DataSourceReference>
        <DataSetParameters><DataSetParameter Name="@Country"><ReadOnly>false</ReadOnly>
        <Nullable>false</Nullable><OmitFromQuery>false</OmitFromQuery></DataSetParameter></DataSetParameters>
        <CommandText>SELECT city_name, size FROM cities WHERE country = @Country</CommandText></Query>
        <Fields><Field Name="City"><DataField>city_name</DataField><rd:TypeName>System.String</rd:TypeName></Field>
        <Field Name="Size"><DataField>size</DataField><rd:TypeName>System.Int32</rd:TypeName></Field>
        <Field Name="Twice"><Value>=Fields!Size.Value * 2</Value></Field></Fields>{more}</DataSet></SharedDataSet>"#
    );
    SharedDataset { name: name.into(), file: file.into() }
}

#[test]
fn shared_datasets_come_along() {
    let report = |parameters: &str, value: &str| {
        let body = text_box("B", value, "");
        format!(
            r#"<Report xmlns="http://schemas.microsoft.com/sqlserver/reporting/2010/01/reportdefinition"
            ><ReportSections><ReportSection><Body><ReportItems>{body}</ReportItems><Height>5in</Height></Body>
            <Width>6in</Width><Page /></ReportSection></ReportSections>
            <DataSources><DataSource Name="Ours"><DataSourceReference>Shop</DataSourceReference></DataSource></DataSources>
            <DataSets><DataSet Name="D"><SharedDataSet>
            <SharedDataSetReference>/Datasets/Big Cities</SharedDataSetReference>{parameters}</SharedDataSet>
            <Fields><Field Name="Town"><DataField>City</DataField></Field>
            <Field Name="Size"><DataField>Size</DataField></Field>
            <Field Name="Twice"><DataField>Twice</DataField></Field></Fields></DataSet></DataSets>
            <ReportParameters><ReportParameter Name="Land"><DataType>String</DataType><Prompt>Land</Prompt>
            </ReportParameter></ReportParameters></Report>"#
        )
    };
    let given = "<QueryParameters><QueryParameter Name=\"@Country\"><Value>=Parameters!Land.Value</Value>\
        </QueryParameter></QueryParameters>";
    let filter = "<Filters><Filter><FilterExpression>=Fields!City.Value</FilterExpression>\
        <Operator>NotEqual</Operator><FilterValues><FilterValue>X</FilterValue></FilterValues></Filter></Filters>";
    let convert = |rdl: &str, files: &[SharedDataset]| import(rdl.as_bytes(), "R", files).unwrap();

    let rdl = report(given, "=First(Fields!Town.Value) &amp; Sum(Fields!Size.Value)");
    let files = [shared("Other", "<Nonsense>1</Nonsense>"), shared("big cities", filter)];
    let imported = convert(&rdl, &files);
    assert_eq!(problems(&imported.report), "");
    let d = &imported.report.datasets[0];
    let Some(Source::Query { sql, .. }) = &d.source else { panic!("{d:?}") };
    assert_eq!(sql, "SELECT city_name, size FROM cities WHERE country = :Land");
    // The report calls it Town, the shared dataset City, and the database city_name.
    assert!(d.transform.as_ref().unwrap().contains("fields[\"city_name\"]"), "{d:?}");
    let ItemKind::Text(t) = &imported.report.body.items[0].kind else { panic!() };
    assert!(t.text.contains("first(fields[\"city_name\"]"), "{}", t.text);
    assert!(t.text.contains("sum(fields[\"size\"]"), "{}", t.text);
    assert_eq!((imported.data_sources[0].name.as_str(), imported.data_sources.len()), ("Ours", 1));
    assert!(imported.notes.iter().all(|n| !n.must_fix), "{:?}", imported.notes);
    // Nothing is said about a file that the report does not use.
    assert!(!has(&imported.notes, false, "Nonsense"));

    // What cannot be taken over as it is.
    let imported = convert(&report("", "=First(Fields!Twice.Value)"), &[shared("Big Cities", "")]);
    assert!(has(&imported.notes, true, "does not fill in"));
    assert!(imported.notes.iter().any(|n| n.message.contains("expression of its own")));
    let Some(Source::Query { sql, .. }) = &imported.report.datasets[0].source else { panic!() };
    assert!(sql.ends_with(":not_converted_Country"), "{sql}");
    let its_own = filter.replace("<FilterValue>X", "<FilterValue>=Parameters!Land.Value");
    let imported = convert(&rdl, &[shared("Big Cities", &its_own)]);
    assert!(problems(&imported.report).contains("not_converted"));

    let imported = convert(&rdl, &[shared("Small cities", "")]);
    assert!(has(&imported.notes, true, "together with the .rsd file"));
    assert!(imported.report.datasets[0].source.is_none());
    assert_eq!(imported.missing, ["Big Cities.rsd"]);

    let error = |file: &[u8]| {
        let wrong = SharedDataset { name: "A".into(), file: file.into() };
        import(rdl.as_bytes(), "R", &[wrong]).unwrap_err().to_string()
    };
    assert!(error(rdl.as_bytes()).starts_with("A.rsd is not a shared dataset"));
    assert!(error(b"<a>").starts_with("A.rsd: the file could not be read"));
}

#[test]
fn texts_with_several_looks() {
    let run = |value: &str, style: &str| {
        format!("<TextRun><Value>{value}</Value><Style>{style}</Style></TextRun>")
    };
    let paragraph = |runs: String| format!("<Paragraph><TextRuns>{runs}</TextRuns></Paragraph>");
    let bold = "<FontWeight>Bold</FontWeight>";
    let first = run("Total: ", "") + &*run("=1 + 1", &format!("<Format>N2</Format>{bold}"));
    let second =
        run("=\"for \" &amp; \"Ann\"", "<Color>Red</Color>") + &*run("", bold) + &*run("!", "");
    let text = format!(
        r#"<Textbox Name="Mixed"><Paragraphs>{}{}</Paragraphs><CanGrow>true</CanGrow><Height>1in</Height><Width>4in</Width></Textbox>"#,
        paragraph(first),
        paragraph(second)
    );
    let imported = small(&text, "");
    assert_eq!(imported.notes, []);
    let ItemKind::Text(t) = &imported.report.body.items[0].kind else { panic!() };
    let parts: Vec<_> = t.parts.iter().map(|p| (&*p.text, p.bold.is_some(), &p.color)).collect();
    let red = Some("#ff0000".to_owned());
    assert_eq!(
        parts,
        [
            ("Total: ", false, &None),
            ("=1 + 1", true, &None),
            ("\n", false, &None),
            ("=\"for \" + \"Ann\"", false, &red),
            ("!", false, &None)
        ]
    );
    same_as_script(&imported.report);
    assert_eq!(pages(&imported.report), ["Total: 2.00|for Ann!"]);
}

/// SSRS gives a table inside another one the rows of the group around it.
#[test]
fn a_table_inside_another_one() {
    let inner = |more: &str| {
        table(
            &text_box(
                "Inner",
                "=Sum(Fields!A.Value) &amp; \"/\" &amp; Sum(Fields!A.Value, \"G\")",
                "",
            ),
            more,
            "",
        )
        .replace("\"T\"", "\"Lines\"")
        .replace("<Group Name=\"G\">", "<Group Name=\"H\">")
    };
    let imported = small(&table(&inner(""), "<DataSetName>D</DataSetName>", ""), DATA);
    assert_eq!(problems(&imported.report), "");
    assert!(!imported.notes.iter().any(|n| n.must_fix), "{:?}", imported.notes);
    let json = serde_json::to_value(&imported.report).unwrap();
    let held = &json["body"]["items"][0]["rows"][0]["cells"][0]["content"]["items"][0];
    assert_eq!(held["type"], "tablix");
    assert_eq!(held["dataset"], "D", "it goes without saying");
    let text = held["rows"][0]["cells"][0]["content"]["text"].as_str().unwrap();
    assert!(text.contains("sum(fields[\"a\"], \"G\")"), "{text}");

    let other =
        DATA.replace("</DataSets>", &DATA.replace("<DataSets>", "").replace("\"D\"", "\"E\""));
    let imported = small(
        &table(&inner("<DataSetName>E</DataSetName>"), "<DataSetName>D</DataSetName>", ""),
        &other,
    );
    assert!(has(&imported.notes, true, "outer.order_id"), "{:?}", imported.notes);
}
