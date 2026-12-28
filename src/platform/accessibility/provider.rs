//! The current view owns each agile COM object. Clients can hold old objects, so the
//! reverse edge is weak and every callback validates identity against the published view.

mod patterns;
mod scroll;

use std::mem::discriminant;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::Weak;

use windows::Win32::Foundation::{E_UNEXPECTED, RECT};
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    IInvokeProvider, IRangeValueProvider, IRawElementProviderFragment,
    IRawElementProviderFragmentRoot, IRawElementProviderSimple, IScrollItemProvider,
    IScrollProvider, ISelectionItemProvider, ISelectionProvider, NavigateDirection,
    NavigateDirection_FirstChild, NavigateDirection_LastChild, NavigateDirection_NextSibling,
    NavigateDirection_Parent, NavigateDirection_PreviousSibling, ProviderOptions,
    ProviderOptions_ProviderOwnsSetFocus, ProviderOptions_ServerSideProvider,
    UIA_AutomationIdPropertyId, UIA_ButtonControlTypeId, UIA_ControlTypePropertyId,
    UIA_FrameworkIdPropertyId, UIA_FullDescriptionPropertyId, UIA_HasKeyboardFocusPropertyId,
    UIA_HelpTextPropertyId, UIA_InvokePatternId, UIA_IsContentElementPropertyId,
    UIA_IsControlElementPropertyId, UIA_IsEnabledPropertyId, UIA_IsKeyboardFocusablePropertyId,
    UIA_IsOffscreenPropertyId, UIA_NamePropertyId, UIA_PATTERN_ID, UIA_PROPERTY_ID,
    UIA_PaneControlTypeId, UIA_ProgressBarControlTypeId, UIA_RadioButtonControlTypeId,
    UIA_RangeValuePatternId, UIA_ScrollItemPatternId, UIA_ScrollPatternId,
    UIA_SelectionItemPatternId, UIA_SelectionPatternId, UIA_TextControlTypeId,
    UiaHostProviderFromHwnd, UiaRect,
};
use windows_core::{ComObject, Error, IUnknown, IUnknownImpl, Interface, Result, implement};

use super::abi::{
    self, Fragment, Fragment_Impl, FragmentRoot, FragmentRoot_Impl, Out, Simple, Simple_Impl,
};
use super::{Action, Bridge, Item, PageKey, Role, Tree, Viewport, invalid, unavailable};

pub(super) struct View {
    pub(super) page: PageKey,
    pub(super) viewport: Option<Viewport>,
    pub(super) bounds: RECT,
    radius: i32,
    pub(super) focus: Option<u32>,
    pub(super) entries: Vec<Entry>,
    pub(super) status: Option<String>,
    root: ComObject<Root>,
}

pub(super) struct Entry {
    pub(super) item: Item,
    pub(super) child: ComObject<Child>,
}

impl Entry {
    pub(super) fn provider(&self) -> Result<IRawElementProviderSimple> {
        self.child.to_interface::<Simple>().cast()
    }

    fn fragment(&self) -> Result<IRawElementProviderFragment> {
        self.child.to_interface::<Fragment>().cast()
    }
}

impl View {
    pub(super) fn empty(bridge: Weak<Bridge>) -> Self {
        Self {
            page: None,
            viewport: None,
            bounds: RECT::default(),
            radius: 0,
            focus: None,
            entries: Vec::new(),
            status: None,
            root: ComObject::new(Root {
                element: Element { bridge, id: None },
            }),
        }
    }

    pub(super) fn replace(&self, tree: Tree) -> Self {
        let entries = tree
            .items
            .into_iter()
            .map(|item| {
                let child = self
                    .find(item.id)
                    .filter(|entry| {
                        self.page == tree.page
                            && discriminant(&entry.item.role) == discriminant(&item.role)
                    })
                    .map(|entry| entry.child.clone())
                    .unwrap_or_else(|| {
                        ComObject::new(Child {
                            element: Element {
                                bridge: self.root.element.bridge.clone(),
                                id: Some(item.id),
                            },
                        })
                    });

                Entry { item, child }
            })
            .collect();

        Self {
            page: tree.page,
            viewport: tree.viewport,
            bounds: tree.bounds,
            radius: tree.radius,
            focus: tree.focus,
            entries,
            status: tree.status,
            root: self.root.clone(),
        }
    }

    fn inside(&self, x: f64, y: f64) -> bool {
        let (left, top) = (f64::from(self.bounds.left), f64::from(self.bounds.top));
        let (right, bottom) = (f64::from(self.bounds.right), f64::from(self.bounds.bottom));
        if !(left <= x && x < right && top <= y && y < bottom) {
            return false;
        }

        let radius = f64::from(self.radius.max(0)).min((right - left).min(bottom - top) / 2.0);
        let dx = (radius - (x - left).min(right - x)).max(0.0);
        let dy = (radius - (y - top).min(bottom - y)).max(0.0);
        dx * dx + dy * dy <= radius * radius
    }

    pub(super) fn find(&self, id: u32) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.item.id == id)
    }

    pub(super) fn entry(&self, element: &Element) -> Option<&Entry> {
        self.find(element.id?)
            .filter(|entry| ptr::eq(&entry.child.element, element))
    }

    pub(super) fn provider(&self) -> Result<IRawElementProviderSimple> {
        self.root.to_interface::<Simple>().cast()
    }

    pub(super) fn has_group(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| matches!(entry.item.role, Role::Radio(_)))
    }

    pub(super) fn selected(&self) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|entry| entry.item.role == Role::Radio(true))
    }

    fn focused(&self) -> Option<&Entry> {
        self.focus.and_then(|id| self.find(id))
    }

    fn navigate(
        &self,
        from: Option<&Entry>,
        direction: NavigateDirection,
    ) -> Result<Option<IRawElementProviderFragment>> {
        let neighbor = if let Some(entry) = from {
            let index = self
                .entries
                .iter()
                .position(|node| ptr::eq(node, entry))
                .ok_or_else(unavailable)?;

            if direction == NavigateDirection_Parent {
                return self.root.to_interface::<Fragment>().cast().map(Some);
            } else if direction == NavigateDirection_NextSibling {
                self.entries.get(index + 1)
            } else if direction == NavigateDirection_PreviousSibling {
                index.checked_sub(1).and_then(|i| self.entries.get(i))
            } else {
                None
            }
        } else if direction == NavigateDirection_FirstChild {
            self.entries.first()
        } else if direction == NavigateDirection_LastChild {
            self.entries.last()
        } else {
            None
        };

        neighbor.map(Entry::fragment).transpose()
    }
}

#[implement(Simple, Fragment, FragmentRoot, ISelectionProvider, IScrollProvider)]
struct Root {
    element: Element,
}

#[implement(
    Simple,
    Fragment,
    IInvokeProvider,
    ISelectionItemProvider,
    IScrollItemProvider,
    IRangeValueProvider
)]
pub(super) struct Child {
    pub(super) element: Element,
}

pub(super) struct Element {
    bridge: Weak<Bridge>,
    id: Option<u32>,
}

impl Element {
    fn call<T>(&self, f: impl FnOnce(&Bridge, &View, Option<&Entry>) -> Result<T>) -> Result<T> {
        let bridge = self.bridge.upgrade().ok_or_else(unavailable)?;

        let result = catch_unwind(AssertUnwindSafe(|| {
            let view = bridge.view()?;
            let entry = if self.id.is_some() {
                Some(view.entry(self).ok_or_else(unavailable)?)
            } else {
                None
            };

            f(&bridge, &view, entry)
        }));

        result.unwrap_or_else(|_| {
            bridge.fail();
            Err(Error::from_hresult(E_UNEXPECTED))
        })
    }
}

trait Provider: IUnknownImpl {
    fn element(&self) -> &Element;
}

impl Provider for Root_Impl {
    fn element(&self) -> &Element {
        &self.element
    }
}

impl Provider for Child_Impl {
    fn element(&self) -> &Element {
        &self.element
    }
}

impl<P: Provider> Simple_Impl for P {
    unsafe fn options(&self, out: Out<ProviderOptions>) -> Result<()> {
        out.reply(|| Ok(ProviderOptions_ServerSideProvider | ProviderOptions_ProviderOwnsSetFocus))
    }

    unsafe fn pattern(&self, id: UIA_PATTERN_ID, out: Out<Option<IUnknown>>) -> Result<()> {
        out.reply(|| {
            self.element().call(|_, view, entry| {
                let pattern = match entry {
                    Some(node) if id == UIA_InvokePatternId && node.item.role == Role::Button => {
                        Some(node.child.to_interface::<IInvokeProvider>().into())
                    }
                    Some(node)
                        if id == UIA_SelectionItemPatternId
                            && matches!(node.item.role, Role::Radio(_)) =>
                    {
                        Some(node.child.to_interface::<ISelectionItemProvider>().into())
                    }
                    Some(node)
                        if id == UIA_RangeValuePatternId
                            && matches!(node.item.role, Role::Range(_)) =>
                    {
                        Some(node.child.to_interface::<IRangeValueProvider>().into())
                    }
                    Some(node) if id == UIA_ScrollItemPatternId && view.viewport.is_some() => {
                        Some(node.child.to_interface::<IScrollItemProvider>().into())
                    }
                    None if id == UIA_ScrollPatternId && view.viewport.is_some() => {
                        Some(view.root.to_interface::<IScrollProvider>().into())
                    }
                    None if id == UIA_SelectionPatternId && view.has_group() => {
                        Some(view.root.to_interface::<ISelectionProvider>().into())
                    }
                    _ => None,
                };

                Ok(pattern)
            })
        })
    }

    unsafe fn property(&self, id: UIA_PROPERTY_ID, out: Out<VARIANT>) -> Result<()> {
        out.reply(|| {
            self.element()
                .call(|_, view, entry| Ok(property(view, entry.map(|entry| &entry.item), id)))
        })
    }

    unsafe fn host(&self, out: Out<Option<IRawElementProviderSimple>>) -> Result<()> {
        out.reply(|| {
            self.element().call(|bridge, _, entry| {
                if entry.is_some() {
                    return Ok(None);
                }

                // SAFETY: Only the current root is window-backed. UIA resolves the live HWND
                // and returns a strong reference or an error if destruction has begun.
                unsafe { UiaHostProviderFromHwnd(bridge.hwnd()) }.map(Some)
            })
        })
    }
}

fn property(view: &View, item: Option<&Item>, id: UIA_PROPERTY_ID) -> VARIANT {
    let role = item.map(|item| item.role);
    if id == UIA_ControlTypePropertyId {
        let control = match role {
            Some(Role::Button) => UIA_ButtonControlTypeId,
            Some(Role::Radio(_)) => UIA_RadioButtonControlTypeId,
            Some(Role::Range(_)) => UIA_ProgressBarControlTypeId,
            Some(Role::Text | Role::Section) => UIA_TextControlTypeId,
            None => UIA_PaneControlTypeId,
        };

        control.0.into()
    } else if id == UIA_NamePropertyId {
        item.map_or("WinPrompt", |item| &item.name).into()
    } else if id == UIA_AutomationIdPropertyId {
        item.map_or_else(
            || "WinPrompt".into(),
            |item| format!("WinPrompt.{}", item.id).as_str().into(),
        )
    } else if id == UIA_FrameworkIdPropertyId {
        "Win32".into()
    } else if id == UIA_FullDescriptionPropertyId || id == UIA_HelpTextPropertyId {
        item.filter(|item| !item.description.is_empty())
            .map(|item| item.description.as_str().into())
            .unwrap_or_default()
    } else if id == UIA_HasKeyboardFocusPropertyId {
        item.is_some_and(|item| view.focus == Some(item.id)).into()
    } else if id == UIA_IsKeyboardFocusablePropertyId {
        role.is_some_and(Role::focusable).into()
    } else if id == UIA_IsOffscreenPropertyId {
        super::offscreen(item.map_or(view.bounds, |item| item.bounds)).into()
    } else if id == UIA_IsEnabledPropertyId
        || id == UIA_IsControlElementPropertyId
        || id == UIA_IsContentElementPropertyId
    {
        true.into()
    } else {
        VARIANT::default()
    }
}

impl<P: Provider> Fragment_Impl for P {
    unsafe fn navigate(
        &self,
        direction: NavigateDirection,
        out: Out<Option<IRawElementProviderFragment>>,
    ) -> Result<()> {
        out.reply(|| {
            self.element()
                .call(|_, view, entry| view.navigate(entry, direction))
        })
    }

    unsafe fn runtime_id(&self, out: Out<*mut SAFEARRAY>) -> Result<()> {
        out.reply(|| {
            self.element().call(|_, _, entry| {
                entry.map_or(Ok(ptr::null_mut()), |node| abi::runtime_id(node.item.id))
            })
        })
    }

    unsafe fn bounds(&self, out: Out<UiaRect>) -> Result<()> {
        out.reply(|| {
            self.element().call(|_, view, entry| {
                let rect = entry.map_or(view.bounds, |node| node.item.bounds);
                Ok(UiaRect {
                    left: rect.left.into(),
                    top: rect.top.into(),
                    width: f64::from(rect.right) - f64::from(rect.left),
                    height: f64::from(rect.bottom) - f64::from(rect.top),
                })
            })
        })
    }

    unsafe fn embedded(&self, out: Out<*mut SAFEARRAY>) -> Result<()> {
        out.reply(|| Ok(ptr::null_mut()))
    }

    unsafe fn set_focus(&self) -> Result<()> {
        self.element().call(|bridge, view, entry| {
            let target = entry
                .or_else(|| view.focused())
                .or_else(|| view.entries.iter().find(|node| node.item.role.focusable()))
                .filter(|node| node.item.role.focusable())
                .ok_or_else(invalid)?;
            bridge.post(view, Some(target), Action::Focus(target.item.id))
        })
    }

    unsafe fn root(&self, out: Out<Option<IRawElementProviderFragmentRoot>>) -> Result<()> {
        out.reply(|| {
            self.element()
                .call(|_, view, _| view.root.to_interface::<FragmentRoot>().cast().map(Some))
        })
    }
}

impl FragmentRoot_Impl for Root_Impl {
    unsafe fn hit(
        &self,
        x: f64,
        y: f64,
        out: Out<Option<IRawElementProviderFragment>>,
    ) -> Result<()> {
        out.reply(|| {
            self.element.call(|_, view, _| {
                if !view.inside(x, y) {
                    return Ok(None);
                }

                view.entries
                    .iter()
                    .find(|entry| {
                        let b = entry.item.bounds;
                        x >= f64::from(b.left)
                            && x < f64::from(b.right)
                            && y >= f64::from(b.top)
                            && y < f64::from(b.bottom)
                    })
                    .map(Entry::fragment)
                    .transpose()
            })
        })
    }

    unsafe fn focus(&self, out: Out<Option<IRawElementProviderFragment>>) -> Result<()> {
        out.reply(|| {
            self.element
                .call(|_, view, _| view.focused().map(Entry::fragment).transpose())
        })
    }
}
