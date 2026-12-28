use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::UI::Accessibility::{
    IInvokeProvider_Impl, IRangeValueProvider_Impl, IRawElementProviderSimple,
    ISelectionItemProvider_Impl, ISelectionProvider_Impl,
};
use windows_core::{BOOL, Result};

use super::{Action, Child_Impl, Role, Root_Impl, abi, invalid};

impl IInvokeProvider_Impl for Child_Impl {
    fn Invoke(&self) -> Result<()> {
        self.element.call(|bridge, view, entry| {
            let target = entry
                .filter(|node| node.item.role == Role::Button)
                .ok_or_else(invalid)?;
            bridge.post(view, Some(target), Action::Invoke(target.item.id))
        })
    }
}

impl ISelectionProvider_Impl for Root_Impl {
    fn GetSelection(&self) -> Result<*mut SAFEARRAY> {
        self.element.call(|_, view, _| {
            if !view.has_group() {
                return Err(invalid());
            }
            // A paged bucket list can show alternatives while the selected
            // bucket is on another page. The current group is then empty.
            let provider = view.selected().map(|item| item.provider()).transpose()?;
            abi::selection(provider.as_ref())
        })
    }

    fn CanSelectMultiple(&self) -> Result<BOOL> {
        Ok(false.into())
    }

    fn IsSelectionRequired(&self) -> Result<BOOL> {
        self.element
            .call(|_, view, _| Ok(view.selected().is_some().into()))
    }
}

impl ISelectionItemProvider_Impl for Child_Impl {
    fn Select(&self) -> Result<()> {
        self.element.call(|bridge, view, entry| {
            let target = entry
                .filter(|node| matches!(node.item.role, Role::Radio(_)))
                .ok_or_else(invalid)?;
            bridge.post(view, Some(target), Action::Invoke(target.item.id))
        })
    }

    fn AddToSelection(&self) -> Result<()> {
        self.element.call(|bridge, view, entry| {
            let target = entry.ok_or_else(invalid)?;
            match target.item.role {
                Role::Radio(true) => Ok(()),
                Role::Radio(false) if view.selected().is_none() => {
                    bridge.post(view, Some(target), Action::Invoke(target.item.id))
                }
                _ => Err(invalid()),
            }
        })
    }

    fn RemoveFromSelection(&self) -> Result<()> {
        if self.IsSelected()?.as_bool() {
            Err(invalid())
        } else {
            Ok(())
        }
    }

    fn IsSelected(&self) -> Result<BOOL> {
        self.element
            .call(|_, _, entry| match entry.map(|node| node.item.role) {
                Some(Role::Radio(selected)) => Ok(selected.into()),
                _ => Err(invalid()),
            })
    }

    fn SelectionContainer(&self) -> Result<IRawElementProviderSimple> {
        self.element.call(|_, view, entry| {
            if !entry.is_some_and(|node| matches!(node.item.role, Role::Radio(_))) {
                return Err(invalid());
            }
            view.provider()
        })
    }
}

impl IRangeValueProvider_Impl for Child_Impl {
    fn SetValue(&self, _: f64) -> Result<()> {
        Err(invalid())
    }

    fn Value(&self) -> Result<f64> {
        self.element
            .call(|_, _, entry| match entry.map(|node| node.item.role) {
                Some(Role::Range(value @ 0..=100)) => Ok(value.into()),
                _ => Err(invalid()),
            })
    }

    fn IsReadOnly(&self) -> Result<BOOL> {
        Ok(true.into())
    }

    fn Maximum(&self) -> Result<f64> {
        Ok(100.0)
    }

    fn Minimum(&self) -> Result<f64> {
        Ok(0.0)
    }

    fn LargeChange(&self) -> Result<f64> {
        Ok(f64::NAN)
    }

    fn SmallChange(&self) -> Result<f64> {
        Ok(f64::NAN)
    }
}
