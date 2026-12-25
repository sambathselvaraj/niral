//! Finding elements by name. RDL puts everything in one namespace, apart from extras of the
//! design tools.

use roxmltree::Node;

pub type Xml<'a> = Node<'a, 'a>;

fn is(node: &Xml, name: &str) -> bool {
    node.is_element()
        && node.tag_name().name() == name
        && node.tag_name().namespace() == node.document().root_element().tag_name().namespace()
}

pub fn children<'a>(node: Xml<'a>, name: &'static str) -> impl Iterator<Item = Xml<'a>> {
    node.children().filter(move |n| is(n, name))
}

/// The element at the end of a path such as `TablixBody/TablixRows`.
pub fn find<'a>(node: Xml<'a>, path: &str) -> Option<Xml<'a>> {
    path.split('/').try_fold(node, |node, name| node.children().find(|n| is(n, name)))
}

/// The entries of a list, such as `TablixMembers/TablixMember`.
pub fn list<'a>(node: Xml<'a>, path: &str, name: &'static str) -> Vec<Xml<'a>> {
    find(node, path).map(|n| children(n, name).collect()).unwrap_or_default()
}

/// The text of an element, unless there is none.
pub fn text<'a>(node: Xml<'a>, path: &str) -> Option<&'a str> {
    find(node, path)?.text().filter(|t| !t.trim().is_empty())
}

pub fn is_true(node: Xml, path: &str) -> bool {
    text(node, path).is_some_and(|t| t.trim().eq_ignore_ascii_case("true"))
}

pub fn name<'a>(node: Xml<'a>) -> &'a str {
    node.attribute("Name").unwrap_or_default()
}
