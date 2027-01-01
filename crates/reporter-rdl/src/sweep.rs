//! Looks for whatever the rest of the import does not know, so that nothing is lost quietly.

use crate::report::Importer;
use crate::xml::{Xml, find, is_true, name, text};

/// What the import reads, or what makes no difference on paper.
const KNOWN: &[&str] = &[
    // The file and its data.
    "AutoRefresh",
    "Author",
    "Body",
    "CommandText",
    "CommandType",
    "ConsumeContainerWhitespace",
    "DataElementName",
    "DataElementOutput",
    "DataElementStyle",
    "DataField",
    "DataSchema",
    "DataSet",
    "DataSetName",
    "DataSetParameter",
    "DataSetParameters",
    "DataSets",
    "DataSourceName",
    "DataSourceReference",
    "DataTransform",
    "DeferVariableEvaluation",
    "Description",
    "Field",
    "Fields",
    "Filter",
    "FilterExpression",
    "Filters",
    "FilterValue",
    "FilterValues",
    "Language",
    "Operator",
    "Query",
    "QueryParameter",
    "QueryParameters",
    "Report",
    "ReportSection",
    "ReportSections",
    "SharedDataSet",
    "SharedDataSetReference",
    "Timeout",
    "Value",
    // Parameters.
    "AllowBlank",
    "DataSetReference",
    "DataType",
    "DefaultValue",
    "Hidden",
    "Label",
    "LabelField",
    "MultiValue",
    "Nullable",
    "ParameterValue",
    "ParameterValues",
    "Prompt",
    "ReportParameter",
    "ReportParameters",
    "UsedInQuery",
    "ValidValues",
    "ValueField",
    "Values",
    // The page.
    "BottomMargin",
    "Columns",
    "ColumnSpacing",
    "Height",
    "InteractiveHeight",
    "InteractiveWidth",
    "LeftMargin",
    "Page",
    "PageFooter",
    "PageHeader",
    "PageHeight",
    "PageWidth",
    "PrintOnFirstPage",
    "PrintOnLastPage",
    "ReportItems",
    "RightMargin",
    "TopMargin",
    "Width",
    // Components and their looks.
    "BackgroundColor",
    "BackgroundImage",
    "Border",
    "BottomBorder",
    "BreakLocation",
    "CanGrow",
    "Color",
    "Disabled",
    "FontFamily",
    "FontSize",
    "FontStyle",
    "FontWeight",
    "Format",
    "HideDuplicates",
    "Image",
    "KeepTogether",
    "Left",
    "LeftBorder",
    "Line",
    "MarkupType",
    "MIMEType",
    "PaddingBottom",
    "PaddingLeft",
    "PaddingRight",
    "PaddingTop",
    "PageBreak",
    "Paragraph",
    "Paragraphs",
    "Rectangle",
    "ResetPageNumber",
    "RightBorder",
    "Sizing",
    "Source",
    "Style",
    "TextAlign",
    "Textbox",
    "TextDecoration",
    "TextRun",
    "TextRuns",
    "ToggleItem",
    "Top",
    "TopBorder",
    "VerticalAlign",
    "Visibility",
    "WritingMode",
    "ZIndex",
    // Tables.
    "CellContents",
    "ColSpan",
    "Direction",
    "FixedColumnHeaders",
    "FixedData",
    "FixedRowHeaders",
    "Group",
    "GroupExpression",
    "GroupExpressions",
    "KeepWithGroup",
    "NoRowsMessage",
    "Parent",
    "RepeatColumnHeaders",
    "RepeatOnNewPage",
    "RepeatRowHeaders",
    "RowSpan",
    "Size",
    "SortExpression",
    "SortExpressions",
    "Tablix",
    "TablixBody",
    "TablixCell",
    "TablixCells",
    "TablixColumn",
    "TablixColumnHierarchy",
    "TablixColumns",
    "TablixCorner",
    "TablixCornerCell",
    "TablixCornerRow",
    "TablixCornerRows",
    "TablixHeader",
    "TablixMember",
    "TablixMembers",
    "TablixRow",
    "TablixRowHierarchy",
    "TablixRows",
];

/// Reported as a whole, or read in full, or none of the reader's business.
const WHOLE: &[&str] = &[
    "Chart",
    "Code",
    "CustomReportItem",
    "DataSources",
    "EmbeddedImages",
    "GaugePanel",
    "Map",
    "ReportParametersLayout",
    "Subreport",
];

/// Values that ask for nothing special.
const USUAL: &[&str] = &["", "None", "Default", "Auto", "false", "0", "0pt", "0in", "0cm", "0mm"];

fn message(element: &str) -> String {
    match element {
        "ActionInfo" => "A link, or a jump to another report, was left out.".into(),
        "UserSort" => "Sorting with a click was left out.".into(),
        "DocumentMapLabel" => "Its entry in the document map was left out.".into(),
        "ToolTip" => "The text shown under the mouse pointer was left out.".into(),
        "CanShrink" => "SSRS makes this box smaller if its text is short. Niral does not.".into(),
        "HideIfNoRows" => {
            "SSRS hides this row or column if there is no data. Niral shows it.".into()
        }
        "Variables" => "Variables were left out. Write their values where they are used.".into(),
        "CodeModules" | "Classes" => "The report uses program libraries of its own.".into(),
        "Collation"
        | "CaseSensitivity"
        | "AccentSensitivity"
        | "KanatypeSensitivity"
        | "WidthSensitivity" => {
            "SSRS had its own rules for comparing texts. Niral compares them letter by letter."
                .into()
        }
        _ => format!("\"{element}\" was left out, because Niral does not have it."),
    }
}

/// The component, dataset or parameter an element belongs to, as other notes call it.
fn owner(node: Xml) -> String {
    let is = |n: &Xml, names: &[&str]| names.contains(&n.tag_name().name());
    let has_name = |n: &Xml| {
        !name(*n).is_empty()
            && !is(n, &["Group", "Field", "QueryParameter", "DataSetParameter", "ChartSeries"])
    };
    let Some(owner) = node.ancestors().find(has_name) else { return String::new() };
    let in_cell = owner.parent().is_some_and(|p| is(&p, &["CellContents"]));
    let table = owner.ancestors().find(|a| is(a, &["Tablix"])).filter(|_| in_cell);
    match table {
        Some(table) => format!("{} (in {})", name(owner), name(table)),
        None => name(owner).into(),
    }
}

impl Importer<'_> {
    pub fn sweep(&mut self, root: Xml) {
        let mut next = Some(root);
        while let Some(node) = next {
            // `traverse` cannot leave out what is inside an element.
            let inside = self.visit(node, root).then(|| node.first_child()).flatten();
            next = inside.or_else(|| node.ancestors().find_map(|a| a.next_sibling()));
        }
    }

    /// Whether to look inside.
    fn visit(&mut self, node: Xml, root: Xml) -> bool {
        let element = node.tag_name();
        if !node.is_element() || element.namespace() != root.tag_name().namespace() {
            return false;
        }
        let element = element.name();
        if WHOLE.contains(&element) {
            return false;
        }
        match element {
            "Textbox" if !is_true(node, "CanGrow") => self.check(
                &owner(node),
                "SSRS cuts off text that does not fit this box. Niral makes the box taller.",
                None,
            ),
            // The other places are read together with the component.
            "Style" => {
                let of = node.parent().map(|p| p.tag_name().name()).unwrap_or_default();
                let place = match of {
                    "Body" => "the page",
                    "PageHeader" => "the page header",
                    "PageFooter" => "the page footer",
                    "Page" => "the paper",
                    "Tablix" => "the whole table",
                    _ => return true,
                };
                let color = text(node, "BackgroundColor").is_some_and(|c| c != "Transparent");
                let lines = of != "Tablix"
                    && ["Border", "TopBorder", "BottomBorder", "LeftBorder", "RightBorder"]
                        .iter()
                        .any(|b| text(node, &format!("{b}/Style")).is_some_and(|s| s != "None"));
                if color || lines || find(node, "BackgroundImage").is_some() {
                    let what = format!("The background or border of {place} was left out.");
                    self.check(&owner(node), &what, text(node, "BackgroundColor"));
                }
            }
            _ if KNOWN.contains(&element) => {}
            _ => {
                let empty = !node.has_children() && node.attributes().len() == 0;
                let value = node.text().unwrap_or_default().trim();
                let plain = !node.children().any(|c| c.is_element());
                if empty || plain && USUAL.iter().any(|u| u.eq_ignore_ascii_case(value)) {
                    return false;
                }
                let original = Some(value).filter(|v| plain && v.starts_with('='));
                self.check(&owner(node), &message(element), original);
                return false;
            }
        }
        true
    }
}
