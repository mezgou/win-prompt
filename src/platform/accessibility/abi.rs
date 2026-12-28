//! UIA permits a successful null interface result for navigation, focus, host and patterns.
//! The generated windows-rs 0.62 provider traits return non-null interfaces on success.
//! Keep their exact IID and vtable order, but explicitly initialize each COM out parameter.

use std::ffi::c_void;
use std::ptr;

use windows::Win32::Foundation::{E_OUTOFMEMORY, E_POINTER};
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARENUM, VARIANT, VT_I4, VT_UNKNOWN};
use windows::Win32::UI::Accessibility::{
    IRawElementProviderFragment, IRawElementProviderFragmentRoot, IRawElementProviderSimple,
    NavigateDirection, ProviderOptions, UIA_PATTERN_ID, UIA_PROPERTY_ID, UiaAppendRuntimeId,
    UiaRect,
};
use windows_core::{Error, IUnknown, IUnknown_Vtbl, Interface, Result, interface};

#[repr(transparent)]
pub(super) struct Out<T>(*mut T);

impl<T: Default> Out<T> {
    pub(super) fn reply(self, compute: impl FnOnce() -> Result<T>) -> Result<()> {
        if self.0.is_null() {
            return Err(Error::from_hresult(E_POINTER));
        }

        let (value, status) = match compute() {
            Ok(value) => (value, Ok(())),
            Err(error) => (T::default(), Err(error)),
        };

        // SAFETY: Only our COM thunks construct Out. UIA supplies writable, possibly
        // uninitialized storage for exactly one result, valid for this call. On success
        // transfer ownership to the caller. A failed operation leaves an empty result.
        unsafe { self.0.write(value) };
        status
    }
}

// SAFETY: IRawElementProviderSimple uses these four methods after IUnknown.
// Option<Interface> has the nullable pointer ABI of a COM interface result.
#[interface("d6dd68d1-86fd-4332-8666-9abedea2d24c")]
pub(super) unsafe trait Simple: IUnknown {
    fn options(&self, out: Out<ProviderOptions>) -> Result<()>;
    fn pattern(&self, id: UIA_PATTERN_ID, out: Out<Option<IUnknown>>) -> Result<()>;
    fn property(&self, id: UIA_PROPERTY_ID, out: Out<VARIANT>) -> Result<()>;
    fn host(&self, out: Out<Option<IRawElementProviderSimple>>) -> Result<()>;
}

// SAFETY: IRawElementProviderFragment uses the SDK's six method signatures in this order.
#[interface("f7063da8-8359-439c-9297-bbc5299a7d87")]
pub(super) unsafe trait Fragment: IUnknown {
    fn navigate(
        &self,
        direction: NavigateDirection,
        out: Out<Option<IRawElementProviderFragment>>,
    ) -> Result<()>;
    fn runtime_id(&self, out: Out<*mut SAFEARRAY>) -> Result<()>;
    fn bounds(&self, out: Out<UiaRect>) -> Result<()>;
    fn embedded(&self, out: Out<*mut SAFEARRAY>) -> Result<()>;
    fn set_focus(&self) -> Result<()>;
    fn root(&self, out: Out<Option<IRawElementProviderFragmentRoot>>) -> Result<()>;
}

// SAFETY: IRawElementProviderFragmentRoot takes two doubles followed by the nullable
// provider result in its first method, then only the nullable result in its second.
#[interface("620ce2a5-ab8f-40a9-86cb-de3c75599b58")]
pub(super) unsafe trait FragmentRoot: IUnknown {
    fn hit(&self, x: f64, y: f64, out: Out<Option<IRawElementProviderFragment>>) -> Result<()>;
    fn focus(&self, out: Out<Option<IRawElementProviderFragment>>) -> Result<()>;
}

pub(super) fn runtime_id(id: u32) -> Result<*mut SAFEARRAY> {
    let values = [UiaAppendRuntimeId as i32, id as i32];

    // SAFETY: Each argument points to an i32 in values, which lives until SafeArrayPutElement
    // has copied both values into its VT_I4 storage.
    unsafe { array(VT_I4, values.each_ref().map(|n| ptr::from_ref(n).cast())) }
}

pub(super) fn selection(selected: Option<&IRawElementProviderSimple>) -> Result<*mut SAFEARRAY> {
    // SAFETY: For VT_UNKNOWN the API takes the interface pointer itself and retains it.
    // The provider stays alive for the call, and releasing the array releases its reference.
    unsafe {
        match selected {
            Some(provider) => array(VT_UNKNOWN, [provider.as_raw().cast_const()]),
            None => array(VT_UNKNOWN, []),
        }
    }
}

unsafe fn array<const N: usize>(
    kind: VARENUM,
    values: [*const c_void; N],
) -> Result<*mut SAFEARRAY> {
    // SAFETY: Only vectors of up to two elements are created here. The caller
    // supplies the matching Automation type. The UIA caller takes the completed array.
    let result = unsafe { SafeArrayCreateVector(kind, 0, N as u32) };
    if result.is_null() {
        return Err(Error::from_hresult(E_OUTOFMEMORY));
    }

    for (index, value) in values.iter().enumerate() {
        // SAFETY: The zero-based vector contains this index. The calling helper supplies
        // one live value of the declared element type for each synchronous insertion.
        if let Err(error) = unsafe { SafeArrayPutElement(result, &(index as i32), *value) } {
            // SAFETY: Ownership has not transferred. Destroy any initialized elements too.
            let _ = unsafe { SafeArrayDestroy(result) };
            return Err(error);
        }
    }

    Ok(result)
}
