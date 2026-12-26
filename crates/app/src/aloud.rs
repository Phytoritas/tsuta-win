//! The names of buttons for programs that read the screen aloud or press buttons by name, through UI Automation.
//! Such a program gets a snapshot of the current dialog, so it may ask on any thread and never disturbs the drawing.

// The names of Windows are matched below as they are.
#![allow(non_upper_case_globals)]

use crate::app::{App, Dialog, Target};
use crate::geometry::Rect;
use crate::names::Button;
use crate::properties::Tick;
use trellis_words::words;
pub const WM_PRESS: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 9;

#[derive(Clone, Debug, PartialEq)]
pub enum Role {
    Button,
    Item,
    Switch(bool),
    Check(Tick),
    Field(String),
    Text,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub name: String,
    pub area: Rect,
    pub role: Role,
    pub focused: bool,
}

impl App {
    pub(crate) fn speak(&mut self, area: Rect, name: String, role: Role, focused: bool) {
        if let Some(parts) = &mut self.spoken {
            parts.push(Named { area, name, role, focused });
        }
    }

    pub(crate) fn speak_controls(&mut self) {
        let Some(parts) = self.spoken.as_mut() else { return };
        let held = if let Some(Dialog::Held(held)) = self.dialogs.front() { Some(held.labels()) } else { None };
        let mut buttons = Vec::new();
        for &(area, target) in &self.areas {
            if let Some(labels) = &held {
                if let Target::Dialog(i) = target
                    && let Some(name) = labels.get(i)
                {
                    buttons.push(Named { area, name: name.clone(), role: Role::Button, focused: i == self.dialog_button });
                }
            } else if let Some(names) = &self.batch
                && self.dialogs.is_empty()
            {
                let (name, role, focused) = match target {
                    Target::Field if self.editing.is_some() => {
                        let edit = self.editing.as_ref().expect("field");
                        let name = if !names.replace {
                            words().new_name
                        } else if names.second {
                            words().put_part
                        } else {
                            words().find_part
                        };
                        (name.into(), Role::Field(edit.field.text().into()), true)
                    }
                    Target::Names(Button::Other) => (
                        (if names.second { words().find_part } else { words().put_part }).into(),
                        Role::Field(names.other.text().into()),
                        false,
                    ),
                    Target::Names(Button::Number) => (words().new_name.into(), Role::Switch(!names.replace), false),
                    Target::Names(Button::Replace) => (words().replace_part.into(), Role::Switch(names.replace), false),
                    Target::Names(Button::Keep) => (words().keep_extension.into(), Role::Switch(names.keep), false),
                    Target::Names(Button::Apply) if names.valid() => {
                        ((words().change_many)(names.changed as u64), Role::Button, false)
                    }
                    Target::Names(Button::Cancel) if area.w < self.width => (words().cancel.into(), Role::Button, false),
                    _ => continue,
                };
                buttons.push(Named { area, name, role, focused });
            } else if let Target::Menu(i) = target
                && let Some(menu) = &self.menu
                && let Some(entry) = menu.entries.get(i)
                && entry.enabled
            {
                buttons.push(Named { area, name: entry.text.clone(), role: Role::Button, focused: menu.lead == Some(i) });
            }
        }
        parts.extend(buttons);
    }
}
use std::sync::{Arc, Mutex, PoisonError};
use tsuta_shell::WindowId;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{BSTR, Error, IUnknown, Interface, Result, implement};

/// What a window says. The host changes it after painting, as soon as somebody asked once.
pub struct Page {
    window: WindowId,
    parts: Mutex<Vec<Named>>,
    scale: Mutex<f32>,
}

impl Page {
    pub fn new(window: WindowId) -> Arc<Page> {
        Arc::new(Page { window, parts: Mutex::default(), scale: Mutex::new(1.0) })
    }

    pub fn write(self: &Arc<Self>, parts: Vec<Named>, scale: f32) {
        let mut old = self.parts.lock().unwrap_or_else(PoisonError::into_inner);
        let focus = parts.iter().position(|p| p.focused);
        let moved = focus.filter(|i| old.get(*i).is_none_or(|p| !p.focused || p.name != parts[*i].name));
        let notice = parts
            .iter()
            .enumerate()
            .rev()
            .find(|(i, p)| matches!(p.role, Role::Text) && old.get(*i).is_none_or(|before| before.name != p.name))
            .map(|(i, _)| i);
        *old = parts;
        drop(old);
        *self.scale.lock().unwrap_or_else(PoisonError::into_inner) = scale;
        for (index, event) in [(moved, UIA_AutomationFocusChangedEventId), (notice, UIA_LiveRegionChangedEventId)] {
            if let Some(index) = index {
                let provider: IRawElementProviderSimple = Part(self.clone(), index).into();
                let _ = unsafe { UiaRaiseAutomationEvent(&provider, event) };
            }
        }
    }

    pub fn part(&self, index: usize) -> Result<Named> {
        let parts = self.parts.lock().unwrap_or_else(PoisonError::into_inner);
        parts.get(index).cloned().ok_or_else(|| Error::from_hresult(HRESULT_GONE))
    }

    fn count(&self) -> usize {
        self.parts.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    fn scale(&self) -> f32 {
        *self.scale.lock().unwrap_or_else(PoisonError::into_inner)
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

#[implement(IRawElementProviderSimple, IRawElementProviderFragment, IInvokeProvider, IToggleProvider)]
struct Part(Arc<Page>, usize);

fn part(page: &Arc<Page>, index: usize) -> Result<IRawElementProviderFragment> {
    if index < page.count() { Ok(Part(page.clone(), index).into()) } else { none() }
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
        let index = self.0.parts.lock().unwrap_or_else(PoisonError::into_inner).iter().position(|p| p.focused);
        index.map_or_else(none, |i| part(&self.0, i))
    }
}

impl Part_Impl {
    fn about(&self) -> Result<Named> {
        self.0.part(self.1)
    }

    /// Presses the middle, as the mouse would.
    fn press(&self) -> Result<()> {
        let about = self.about()?;
        let (middle, scale) = (about.area.center(), self.0.scale());
        let (x, y) = ((middle.x * scale) as i32, (middle.y * scale) as i32);
        let place = LPARAM(((y & 0xFFFF) << 16 | x & 0xFFFF) as isize);
        unsafe { PostMessageW(Some(self.0.window.handle()), WM_PRESS, WPARAM(self.1), place) }
    }
}

impl IRawElementProviderSimple_Impl for Part_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }

    fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        let role = self.about()?.role;
        let presses = matches!(role, Role::Button | Role::Switch(_) | Role::Check(_) | Role::Field(_));
        match pattern {
            UIA_InvokePatternId if presses => {
                let own: IInvokeProvider = Part(self.0.clone(), self.1).into();
                own.cast()
            }
            UIA_TogglePatternId if matches!(role, Role::Switch(_) | Role::Check(_)) => {
                let own: IToggleProvider = Part(self.0.clone(), self.1).into();
                own.cast()
            }
            _ => none(),
        }
    }

    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let about = self.about()?;
        Ok(match property {
            UIA_HasKeyboardFocusPropertyId => VARIANT::from(about.focused),
            UIA_IsOffscreenPropertyId if matches!(about.role, Role::Item) => VARIANT::from(false),
            UIA_LiveSettingPropertyId if matches!(about.role, Role::Text) => VARIANT::from(1_i32),
            UIA_ValueValuePropertyId if matches!(about.role, Role::Field(_)) => {
                let Role::Field(value) = about.role else { unreachable!() };
                VARIANT::from(BSTR::from(value.as_str()))
            }
            UIA_IsKeyboardFocusablePropertyId => VARIANT::from(!matches!(about.role, Role::Text)),
            UIA_NamePropertyId => VARIANT::from(BSTR::from(&*match &about.role {
                Role::Field(text) if !text.is_empty() => format!("{} {text}", about.name),
                _ => about.name,
            })),
            UIA_ControlTypePropertyId => VARIANT::from(match about.role {
                Role::Button | Role::Switch(_) => UIA_ButtonControlTypeId.0,
                Role::Item => UIA_ListItemControlTypeId.0,
                Role::Check(_) => UIA_CheckBoxControlTypeId.0,
                Role::Text => UIA_TextControlTypeId.0,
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
            let list = SafeArrayCreateVector(VT_I4, 0, 2);
            if list.is_null() {
                return Err(E_OUTOFMEMORY.into());
            }
            for (place, number) in [UiaAppendRuntimeId as i32, self.1 as i32].into_iter().enumerate() {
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
        Ok(())
    }

    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        whole(&self.0).cast()
    }
}

impl IInvokeProvider_Impl for Part_Impl {
    fn Invoke(&self) -> Result<()> {
        self.press()
    }
}

impl IToggleProvider_Impl for Part_Impl {
    fn Toggle(&self) -> Result<()> {
        self.press()
    }

    fn ToggleState(&self) -> Result<ToggleState> {
        Ok(match self.about()?.role {
            Role::Switch(true) | Role::Check(Tick::On) => ToggleState_On,
            Role::Check(Tick::Mixed) => ToggleState_Indeterminate,
            _ => ToggleState_Off,
        })
    }
}
