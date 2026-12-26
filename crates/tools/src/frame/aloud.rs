//! The names of buttons for programs that read the screen aloud or press buttons by name, through UI Automation.
//! Such a program gets a copy of the visible controls, so it may ask on any thread and never disturbs the drawing.

// The names of Windows are matched below as they are.
#![allow(non_upper_case_globals)]

use super::window::{FOCUS, PRESS, SET_VALUE};
use super::{Hit as Named, Role};
use std::sync::{Arc, Mutex, PoisonError};
use tsuta_shell::WindowId;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{BOOL, BSTR, Error, IUnknown, Interface, PCWSTR, Result, implement};

/// What a window says. The host changes it after painting, as soon as somebody asked once.
pub struct Page {
    window: WindowId,
    parts: Mutex<Vec<Named>>,
    scale: Mutex<f32>,
    focused: Mutex<Option<u64>>,
    edits: Mutex<Vec<(u64, String)>>,
}

impl Page {
    pub fn new(window: WindowId) -> Arc<Page> {
        Arc::new(Page {
            window,
            parts: Mutex::default(),
            scale: Mutex::new(1.0),
            focused: Mutex::default(),
            edits: Mutex::default(),
        })
    }

    pub fn write(&self, parts: Vec<Named>, scale: f32, focused: Option<u64>) {
        let focused = focused.or_else(|| parts.iter().find(|h| matches!(h.role, Role::Document)).map(|h| h.id));
        *self.focused.lock().unwrap_or_else(PoisonError::into_inner) = focused;
        *self.parts.lock().unwrap_or_else(PoisonError::into_inner) = parts;
        *self.scale.lock().unwrap_or_else(PoisonError::into_inner) = scale;
    }

    fn part(&self, index: usize) -> Result<Named> {
        let parts = self.parts.lock().unwrap_or_else(PoisonError::into_inner);
        parts.get(index).cloned().ok_or_else(|| Error::from_hresult(HRESULT_GONE))
    }

    fn count(&self) -> usize {
        self.parts.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    fn scale(&self) -> f32 {
        *self.scale.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn edits(&self) -> Vec<(u64, String)> {
        std::mem::take(&mut *self.edits.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// UIA_E_ELEMENTNOTAVAILABLE.
const HRESULT_GONE: windows::core::HRESULT = windows::core::HRESULT(0x8004_0201_u32 as i32);

/// Nothing, which is no failure.
fn none<T>() -> Result<T> {
    Err(Error::empty())
}

/// Answers WM_GETOBJECT.
pub fn answer(page: &Arc<Page>, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    if lparam.0 as i32 != UiaRootObjectId {
        return None;
    }
    let whole: IRawElementProviderSimple = Whole(page.clone()).into();
    Some(unsafe { UiaReturnRawElementProvider(page.window.handle(), wparam, lparam, &whole) })
}

#[implement(IRawElementProviderSimple, IRawElementProviderFragment, IRawElementProviderFragmentRoot)]
struct Whole(Arc<Page>);

#[implement(IRawElementProviderSimple, IRawElementProviderFragment, IInvokeProvider, IValueProvider)]
struct Part(Arc<Page>, usize, u64);

fn part(page: &Arc<Page>, index: usize) -> Result<IRawElementProviderFragment> {
    if let Ok(hit) = page.part(index) { Ok(Part(page.clone(), index, hit.id).into()) } else { none() }
}

fn whole(page: &Arc<Page>) -> IRawElementProviderFragment {
    Whole(page.clone()).into()
}

impl IRawElementProviderSimple_Impl for Whole_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }

    fn GetPatternProvider(&self, _: UIA_PATTERN_ID) -> Result<IUnknown> {
        none()
    }

    fn GetPropertyValue(&self, _: UIA_PROPERTY_ID) -> Result<VARIANT> {
        // Name and kind come from the window itself.
        Ok(VARIANT::default())
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        unsafe { UiaHostProviderFromHwnd(self.0.window.handle()) }
    }
}

impl IRawElementProviderFragment_Impl for Whole_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        match direction {
            NavigateDirection_FirstChild => part(&self.0, 0),
            NavigateDirection_LastChild => part(&self.0, self.0.count().wrapping_sub(1)),
            _ => none(),
        }
    }

    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }

    fn BoundingRectangle(&self) -> Result<UiaRect> {
        // Windows knows where its window is.
        Ok(UiaRect::default())
    }

    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }

    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }

    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        whole(&self.0).cast()
    }
}

impl IRawElementProviderFragmentRoot_Impl for Whole_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let mut at = POINT { x: x as i32, y: y as i32 };
        let _ = unsafe { ScreenToClient(self.0.window.handle(), &mut at) };
        let scale = self.0.scale();
        let at = tsuta_ui::geometry::Point { x: at.x as f32 / scale, y: at.y as f32 / scale };
        let parts = self.0.parts.lock().unwrap_or_else(PoisonError::into_inner);
        let found = parts.iter().rposition(|part| part.area.contains(at));
        drop(parts);
        found.map_or(Ok(whole(&self.0)), |index| part(&self.0, index))
    }

    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        let focused = *self.0.focused.lock().unwrap_or_else(PoisonError::into_inner);
        let found = self.0.parts.lock().unwrap_or_else(PoisonError::into_inner).iter().position(|p| Some(p.id) == focused);
        found.map_or_else(none, |index| part(&self.0, index))
    }
}

impl Part_Impl {
    fn about(&self) -> Result<Named> {
        // A different action may occupy the same slot after a resize or sort.
        let hit = self.0.part(self.1)?;
        if hit.id != self.2 {
            return Err(Error::from_hresult(HRESULT_GONE));
        }
        Ok(hit)
    }

    fn request(&self, message: u32) -> Result<()> {
        let id = self.about()?.id;
        unsafe { PostMessageW(Some(self.0.window.handle()), message, WPARAM(id as usize), LPARAM((id >> 32) as isize)) }
    }
}

impl IRawElementProviderSimple_Impl for Part_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }

    fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        if pattern == UIA_ValuePatternId && matches!(self.about()?.role, Role::Field(_)) {
            let own: IValueProvider = Part(self.0.clone(), self.1, self.2).into();
            own.cast()
        } else if pattern == UIA_InvokePatternId && !matches!(self.about()?.role, Role::Field(_) | Role::Document) {
            let own: IInvokeProvider = Part(self.0.clone(), self.1, self.2).into();
            own.cast()
        } else {
            none()
        }
    }

    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let about = self.about()?;
        Ok(match property {
            UIA_NamePropertyId => VARIANT::from(BSTR::from(about.name.as_str())),
            UIA_HasKeyboardFocusPropertyId => {
                VARIANT::from(*self.0.focused.lock().unwrap_or_else(PoisonError::into_inner) == Some(about.id))
            }
            UIA_IsKeyboardFocusablePropertyId => VARIANT::from(true),
            UIA_ValueValuePropertyId if let Role::Field(text) = &about.role => VARIANT::from(BSTR::from(text.as_str())),
            UIA_ValueIsReadOnlyPropertyId if matches!(about.role, Role::Field(_)) => VARIANT::from(false),
            UIA_ControlTypePropertyId => VARIANT::from(match about.role {
                Role::Button => UIA_ButtonControlTypeId.0,
                Role::Document => UIA_DocumentControlTypeId.0,
                Role::Row => UIA_ListItemControlTypeId.0,
                Role::Tree => UIA_TreeItemControlTypeId.0,
                Role::Tab => UIA_TabItemControlTypeId.0,
                Role::Scroll(_, _) => UIA_ScrollBarControlTypeId.0,
                Role::Field(_) => UIA_EditControlTypeId.0,
            }),
            UIA_IsControlElementPropertyId | UIA_IsContentElementPropertyId | UIA_IsEnabledPropertyId => VARIANT::from(true),
            _ => VARIANT::default(),
        })
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        none()
    }
}

impl IRawElementProviderFragment_Impl for Part_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        match direction {
            NavigateDirection_Parent => Ok(whole(&self.0)),
            NavigateDirection_NextSibling => part(&self.0, self.1 + 1),
            NavigateDirection_PreviousSibling if self.1 > 0 => part(&self.0, self.1 - 1),
            _ => none(),
        }
    }

    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        unsafe {
            let list = SafeArrayCreateVector(VT_I4, 0, 3);
            if list.is_null() {
                return Err(E_OUTOFMEMORY.into());
            }
            for (place, number) in [UiaAppendRuntimeId as i32, self.2 as i32, (self.2 >> 32) as i32].into_iter().enumerate() {
                SafeArrayPutElement(list, &(place as i32), (&raw const number).cast())?;
            }
            Ok(list)
        }
    }

    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let (area, scale) = (self.about()?.area, f64::from(self.0.scale()));
        let mut corner = POINT::default();
        let _ = unsafe { ClientToScreen(self.0.window.handle(), &mut corner) };
        let pixels = |length: f32| f64::from(length) * scale;
        Ok(UiaRect {
            left: f64::from(corner.x) + pixels(area.x),
            top: f64::from(corner.y) + pixels(area.y),
            width: pixels(area.w),
            height: pixels(area.h),
        })
    }

    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }

    fn SetFocus(&self) -> Result<()> {
        self.request(FOCUS)
    }

    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        whole(&self.0).cast()
    }
}

impl IInvokeProvider_Impl for Part_Impl {
    fn Invoke(&self) -> Result<()> {
        self.request(PRESS)
    }
}

impl IValueProvider_Impl for Part_Impl {
    fn Value(&self) -> Result<BSTR> {
        match self.about()?.role {
            Role::Field(value) => Ok(BSTR::from(value.as_str())),
            _ => Err(E_INVALIDARG.into()),
        }
    }

    fn IsReadOnly(&self) -> Result<BOOL> {
        Ok(BOOL::from(!matches!(self.about()?.role, Role::Field(_))))
    }

    fn SetValue(&self, value: &PCWSTR) -> Result<()> {
        let hit = self.about()?;
        if !matches!(hit.role, Role::Field(_)) || value.is_null() {
            return Err(E_INVALIDARG.into());
        }
        // Only the owning window touches TextField. No pointer is sent in
        // a window message, even when a screen reader is in another process.
        let text = String::from_utf16_lossy(unsafe { value.as_wide() });
        let mut queue = self.0.edits.lock().unwrap_or_else(PoisonError::into_inner);
        queue.push((hit.id, text));
        let sent = unsafe { PostMessageW(Some(self.0.window.handle()), SET_VALUE, WPARAM(0), LPARAM(0)) };
        if sent.is_err() {
            queue.pop();
        }
        sent
    }
}

#[test]
fn an_edit_field_exposes_its_value_but_not_the_next_rows_value() {
    let page = Page::new(WindowId(0));
    let field =
        |id, text: &str| Named { id, name: "Find".into(), area: super::Rect::default(), role: Role::Field(text.to_owned()) };
    page.write(vec![field(11, "잎")], 1., Some(11));
    let item: IRawElementProviderSimple = Part(page.clone(), 0, 11).into();
    let value: IValueProvider = unsafe { item.GetPatternProvider(UIA_ValuePatternId) }.unwrap().cast().unwrap();
    let before = unsafe { value.Value() }.unwrap();
    assert_eq!(String::from_utf16(&before).unwrap(), "잎");
    assert!(!unsafe { value.IsReadOnly() }.unwrap().as_bool());
    page.write(vec![field(12, "바꿀 내용")], 1., Some(12));
    assert_eq!(unsafe { value.Value() }.unwrap_err().code(), HRESULT_GONE);
}
