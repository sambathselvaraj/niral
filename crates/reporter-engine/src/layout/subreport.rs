//! Reports inside a report. Each is evaluated on its own, with its own data, functions and
//! language, and then drawn where it stands.

use super::fragment::{Cursor, Fragment, Pager};
use super::{LayoutError, Renderer, Result, draw_borders};
use crate::compile::{CProp, CReport, CSubreport};
use crate::control::Control;
use crate::display::{Color, Prim, Rect};
use crate::expr::{Context, EvalError, ParamValue, Person};
use crate::text::{Fonts, HAlign, SANS, TextStyle};
use crate::units::Um;
use crate::value::Value;
use crate::{Library, Ready, RenderError};
use chrono::{DateTime, Utc};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// Reports in reports in reports. More is most likely one that contains itself.
const DEEPEST: usize = 5;
/// How many opened reports are kept for the case that the same one comes again.
const KEPT: usize = 8;

/// What a report inside this one needs of the run.
#[derive(Clone, Copy)]
pub(crate) struct Around<'a> {
    pub fonts: &'a Fonts,
    pub user: &'a Person,
    pub run_at: DateTime<Utc>,
    pub library: Option<&'a dyn Library>,
    pub depth: usize,
    pub control: &'a Arc<Control>,
}

/// Another report with its data, ready to be drawn.
pub(crate) struct Inner {
    ready: Ready,
    assets: HashMap<String, Arc<Vec<u8>>>,
    library: Option<Arc<dyn Library>>,
}

/// Says which report it was, in front of the component.
fn inside(name: &str, error: RenderError) -> LayoutError {
    let within = |component: &str| match component {
        "" => name.to_owned(),
        component => format!("{name}, {component}"),
    };
    LayoutError::Inner(Box::new(match error {
        RenderError::Stopped(stop) => return stop.into(),
        RenderError::TooLong => return LayoutError::TooLong,
        RenderError::Invalid(mut problems) => {
            for p in &mut problems {
                p.component = within(&p.component);
            }
            RenderError::Invalid(problems)
        }
        RenderError::Data { dataset, message } => {
            RenderError::Data { dataset: within(&dataset), message }
        }
        RenderError::Inner { component, message } => {
            RenderError::Inner { component: within(&component), message }
        }
        RenderError::Pdf(message) | RenderError::Export(message) => {
            RenderError::Inner { component: name.to_owned(), message }
        }
    }))
}

impl Renderer<'_> {
    /// The values for its parameters. One that fails ends the run, because the report would go
    /// on with its own value instead and could show rows that do not belong here.
    fn given(
        &mut self,
        s: &CSubreport,
        name: &str,
        context: &Context,
    ) -> Result<BTreeMap<String, ParamValue>> {
        let mut given = BTreeMap::new();
        for (key, value) in &s.parameters {
            let value = match value {
                CProp::Fixed(text) => ParamValue::One(Value::Text(text.clone())),
                CProp::Expr(expr) => {
                    self.scripts.eval_many(expr, context).map_err(|e| match e {
                        EvalError::Stop(stop) => stop.into(),
                        EvalError::Expr(e) => {
                            let message = format!("the value for {key}: {e}");
                            inside(name, RenderError::Export(message))
                        }
                    })?
                }
            };
            given.insert(key.clone(), value);
        }
        Ok(given)
    }

    fn open(&mut self, s: &CSubreport, name: &str, context: &Context) -> Result<Arc<Inner>> {
        self.control.check()?;
        let fail = |message: &str| inside(name, RenderError::Export(message.into()));
        let given = self.given(s, name, context)?;
        let key = format!("{} {given:?}", s.report);
        if let Some((_, inner)) = self.opened.iter().find(|(k, _)| *k == key) {
            return Ok(inner.clone());
        }
        if self.around.depth >= DEEPEST {
            return Err(fail("reports are inside each other too deeply"));
        }
        let library =
            self.around.library.ok_or_else(|| fail("other reports cannot be shown here"))?;
        let opened = library.open(&s.report, given).map_err(|e| inside(name, e))?;
        let ready = Ready::new(
            &opened.report,
            opened.data,
            opened.params,
            self.around.user.clone(),
            self.around.run_at,
            self.around.fonts,
            self.around.control,
            false,
        );
        let ready = ready.map_err(|e| inside(name, e))?;
        let inner = Arc::new(Inner { ready, assets: opened.assets, library: opened.library });
        if self.opened.len() == KEPT {
            self.opened.pop_front();
        }
        self.opened.push_back((key, inner.clone()));
        Ok(inner)
    }

    /// Lets another renderer work on a report inside this one.
    pub(super) fn with_report<T>(
        &mut self,
        s: &CSubreport,
        name: &str,
        context: &Context,
        work: impl FnOnce(&mut Renderer, &CReport, &Context) -> Result<T>,
    ) -> Result<T> {
        let inner = self.open(s, name, context)?;
        let Ready { scripts, locale, compiled, context, .. } = &inner.ready;
        let around = Around {
            library: inner.library.as_deref(),
            depth: self.around.depth + 1,
            ..self.around
        };
        let (shaper, control) = (&mut *self.shaper, self.control);
        let mut renderer =
            Renderer::new(scripts, locale, control, &inner.assets, shaper, around, false);
        renderer.cells = self.cells;
        let done = work(&mut renderer, compiled, context).map_err(|e| match e {
            LayoutError::Inner(e) => inside(name, *e),
            other => other,
        })?;
        let Renderer { cells, warnings, .. } = renderer;
        self.cells = cells;
        for w in warnings {
            let component = match w.component.as_str() {
                "" => name.to_owned(),
                component => format!("{name}, {component}"),
            };
            self.warn_times(&component, &w.message, w.count);
        }
        Ok(done)
    }

    /// Draws the body of a report across pages. Returns where it ends.
    pub(super) fn report(
        &mut self,
        pager: &mut Pager,
        s: &CSubreport,
        name: &str,
        context: &Context,
        at: Cursor,
        x: Um,
    ) -> Result<Cursor> {
        self.with_report(s, name, context, |inner, compiled, context| {
            inner.flow(pager, &compiled.body, context, at, x)
        })
    }

    pub(super) fn nested_report(
        &mut self,
        s: &CSubreport,
        width: Um,
        context: &Context,
        name: &str,
    ) -> Result<Fragment> {
        let mut pager = Pager::endless(width);
        let top = Cursor { page: 0, y: Um::ZERO };
        let end = self.report(&mut pager, s, name, context, top, Um::ZERO)?;
        Ok(pager.into_fragment(end.y))
    }

    /// A box with its name, where there is no data.
    pub(super) fn report_stand_in(&mut self, name: &str, rect: Rect) -> Fragment {
        let (ink, line) = (Color([85, 90, 112]), Some((Um(150), Color([148, 152, 176]))));
        let mut out = Fragment { height: rect.height, ..Fragment::default() };
        let style = TextStyle { family: SANS.into(), size: 900, bold: false, italic: false };
        let text: Arc<str> = format!("[{name}]").into();
        let shaped = self.shaper.shape(&text, &style, HAlign::Center, rect.width);
        let top = Um((rect.height - shaped.height()).0 / 2).max(Um::ZERO);
        for (line, l) in shaped.lines.iter().enumerate() {
            let rect = Rect::new(Um::ZERO, top + l.top, rect.width, l.height);
            out.prims.push(Prim::Text { rect, text: shaped.clone(), line, color: ink });
        }
        out = out.clip(rect.height);
        draw_borders(&mut out, &[line; 4], rect.width, Um::ZERO, rect.height, true, true);
        out
    }
}
