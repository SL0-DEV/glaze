//! What a notification can do beyond its words: where a click on it leads, its buttons, and a
//! field to reply in. Its app wrote all that down when it sent it, and Windows passes a click on
//! from its own cards only, which need Explorer. This does the same from ours, through the service
//! behind them. How that is asked isn't documented; a version of Windows that has other interfaces
//! doesn't know these ids. Then a click opens the app.

#![allow(non_snake_case)]

use std::ffi::c_void;
use std::time::{Duration, Instant};

use serde::Serialize;
use windows::Data::Xml::Dom::{XmlDocument, XmlElement};
use windows::Foundation::Collections::{IPropertySet, ValueSet};
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::UI::Notifications::Management::UserNotificationListener;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX, CLSCTX_LOCAL_SERVER, CLSIDFromString, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::System::WinRT::RoActivateInstance;
use windows::Win32::UI::Notifications::{INotificationActivationCallback, NOTIFICATION_USER_INPUT_DATA};
use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, PWSTR, Result, h, interface};
use windows_collections::IVectorView;

use crate::{apps, system};

/// `IWpnPlatform`: what collects them.
#[interface("df8e9480-ca73-448e-b8f0-da000f581428")]
unsafe trait IPlatform: IUnknown {
    fn AppEndpoint(&self) -> HRESULT;
    fn PresentationEndpoint(&self, endpoint: *mut *mut c_void) -> HRESULT;
}

/// `IWpnPresentationEndpoint3`: how what shows them says what became of one.
#[interface("27bdda2d-f4e6-4504-ac60-e5fa4c83f392")]
unsafe trait IReport: IUnknown {
    fn ReportWithInput(&self, app: PCWSTR, id: u32, status: u32, error: HRESULT, arguments: PCWSTR, input: *mut c_void) -> HRESULT;
}

/// `IWpnPresentationEndpoint4`.
#[interface("f728bcbe-212e-4d2e-a3a6-bf05508a55a3")]
unsafe trait IPayload: IUnknown {
    fn Payload(&self, id: u32, xml: *mut PWSTR) -> HRESULT;
}

/// `IWpnToastActivator`, what starts apps. The first three are those of every WinRT object, and never called here.
#[interface("6152e266-8805-4b1e-9fc9-4df263e44e8b")]
unsafe trait IActivator: IUnknown {
    fn GetIids(&self) -> HRESULT;
    fn GetRuntimeClassName(&self) -> HRESULT;
    fn GetTrustLevel(&self) -> HRESULT;
    fn SetContext(&self) -> HRESULT;
    fn Activate(&self, app: *mut c_void, arguments: *mut c_void, kind: *mut c_void, set: *mut c_void, input: *mut c_void) -> HRESULT;
}

const PLATFORM: GUID = GUID::from_u128(0x0c9281f9_6da1_4006_8729_de6e6b61581c);
/// The status that says it was clicked.
const CLICKED: u32 = 1;
/// An app reads what was typed from us, after it was told. So long it has for that.
const READING: Duration = Duration::from_secs(10);
/// So long the notification of an app that Windows starts stays.
const OPENING: Duration = Duration::from_secs(2);
/// So long such an app has to show its window.
const SHOWING: Duration = Duration::from_millis(800);

/// What one can do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Offer {
    pub click: Call,
    pub buttons: Vec<Button>,
    pub field: Option<Field>,
    /// What its other fields, lists to choose from, are set to.
    given: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Button {
    pub label: String,
    /// It stands beside the field and sends what is in it.
    pub sends: bool,
    pub call: Call,
}

/// Where a text is typed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Field {
    id: String,
    pub hint: String,
}

/// What its app hears of a click.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Call {
    how: How,
    what: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
enum How {
    /// The app comes to the front.
    #[default]
    Front,
    Back,
    /// An address opens.
    Link,
    /// Only the notification goes.
    Away,
}

impl Call {
    /// Something comes to the front with it.
    pub fn opens(&self) -> bool {
        matches!(self.how, How::Front | How::Link)
    }
}

impl Offer {
    /// The button that sends what is typed. Without one there is nothing to type for.
    pub fn sends(&self) -> Option<usize> {
        self.field.as_ref()?;
        self.buttons.iter().position(|button| button.sends)
    }

    /// From what the app sent, in the form Windows documents for it.
    pub fn read(xml: &str) -> Option<Self> {
        let document = XmlDocument::new().ok()?;
        document.LoadXml(&HSTRING::from(xml)).ok()?;
        let toast = document.DocumentElement().ok()?;
        let click = call(&toast, "launch")?;
        let mut offer = Self { click, ..Self::default() };
        let all = |tag: &str| -> Vec<XmlElement> {
            let found = document.GetElementsByTagName(&HSTRING::from(tag));
            found.into_iter().flatten().filter_map(|node| node.cast().ok()).collect()
        };
        for input in all("input") {
            let (id, before) = (text(&input, "id"), text(&input, "defaultInput"));
            if text(&input, "type") == "text" {
                // Apps use one at most. A second one is sent empty.
                offer.field = offer.field.take().or(Some(Field { id, hint: text(&input, "placeHolderContent") }));
            } else {
                offer.given.push((id, before));
            }
        }
        for action in all("action") {
            let label = [text(&action, "content"), text(&action, "hint-toolTip")].into_iter().find(|t| !t.trim().is_empty());
            // One without a name is a picture; one from the app's own word list has only a key here.
            let Some(label) = label.filter(|label| !label.starts_with("ms-resource:")) else { continue };
            let Some(call) = call(&action, "arguments") else { continue };
            let to = text(&action, "hint-inputId");
            let sends = !to.is_empty() && offer.field.as_ref().is_some_and(|field| field.id == to);
            offer.buttons.push(Button { label, sends, call });
        }
        Some(offer)
    }

    /// What the app gets with a click: what was typed, and the rest as it came.
    fn input(&self, typed: &str) -> Vec<(String, String)> {
        let field = self.field.iter().map(|field| (field.id.clone(), typed.to_owned()));
        field.chain(self.given.iter().cloned()).collect()
    }
}

fn text(element: &XmlElement, name: &str) -> String {
    element.GetAttribute(&HSTRING::from(name)).unwrap_or_default().to_string()
}

/// `None` for a way only Windows itself can go, such as sending it again in a while.
fn call(element: &XmlElement, arguments: &str) -> Option<Call> {
    let what = text(element, arguments);
    let how = match text(element, "activationType").to_ascii_lowercase().as_str() {
        "" | "foreground" => How::Front,
        "background" => How::Back,
        "protocol" => How::Link,
        "system" if what.eq_ignore_ascii_case("dismiss") => How::Away,
        _ => return None,
    };
    Some(Call { how, what })
}

/// What the notification with this id can do. The thread has COM, and waits for Windows' service:
/// not one that draws.
pub fn offer(id: u32) -> Option<Offer> {
    let mut xml = PWSTR::null();
    // SAFETY: the text is ours to free, once.
    let read = unsafe {
        let asked = endpoint::<IPayload>().and_then(|endpoint| endpoint.Payload(id, &mut xml).ok());
        let read = asked.map(|()| if xml.is_null() { String::new() } else { String::from_utf16_lossy(xml.as_wide()) });
        CoTaskMemFree(Some(xml.0.cast()));
        read
    };
    read.inspect_err(|e| log::info!("notification {id}: what it can do isn't known: {e}")).ok().and_then(|xml| Offer::read(&xml))
}

/// Passes a click on: on one of its buttons with what was typed, or on itself. The notification is
/// done with then. `offer` is asked for when it isn't known.
pub fn press(app: String, id: u32, offer: Option<Offer>, button: Option<usize>, typed: String) {
    let work = move || {
        // Not an apartment of its own: the app reads the input from here while this thread waits.
        // SAFETY: balanced below, when everything of COM's is gone.
        let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        // It says what it can do only while Windows has it.
        let offer = offer.or_else(|| self::offer(id)).unwrap_or_default();
        let lent = pass_on(&app, id, &offer, button, &typed);
        if let Err(error) = UserNotificationListener::Current().and_then(|list| list.RemoveNotification(id)) {
            log::info!("notification {id} stays: {error}");
        }
        if let Some(input) = lent {
            std::thread::sleep(READING);
            drop(input);
        }
        if com {
            // SAFETY: as above.
            unsafe { CoUninitialize() };
        }
    };
    if let Err(error) = std::thread::Builder::new().name("notification".into()).spawn(work) {
        log::warn!("a click on a notification: {error}");
    }
}

/// What was typed, when an app may still read it from us.
fn pass_on(app: &str, id: u32, offer: &Offer, button: Option<usize>, typed: &str) -> Option<ValueSet> {
    let call = button.and_then(|at| offer.buttons.get(at)).map_or(&offer.click, |button| &button.call);
    let input = offer.input(typed);
    match call.how {
        How::Away => None,
        How::Link => {
            // An address, not a program on a drive.
            if call.what.find(':').is_some_and(|at| at > 1) {
                system::open(call.what.clone());
            }
            None
        }
        How::Front | How::Back => {
            // SAFETY: no arguments that could be wrong.
            let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
            let kind = if call.how == How::Front { "foreground" } else { "background" };
            let started = activate(app, &call.what, kind, &input);
            log::info!("notification of {app}: {started:?}");
            // It has heard it all with that. Told once more, or with its notification gone too soon,
            // an app of the Store starts and its window stays hidden. So it can without a reason too:
            // opened as from the Start menu, it shows.
            if matches!(started, Ok(Started::ByWindows)) {
                let began = Instant::now();
                if call.how == How::Front {
                    while window_of(app).is_none() && began.elapsed() < SHOWING {
                        std::thread::sleep(SHOWING / 8);
                    }
                    show(app);
                }
                std::thread::sleep(OPENING.saturating_sub(began.elapsed()));
                return None;
            }
            // Others may wait for it themselves while they run. Windows doesn't say whether one does.
            let told = report(app, id, &call.what, &input);
            if started.is_err() && call.how == How::Front {
                show(app);
            }
            told.inspect_err(|error| log::info!("notification of {app}: {error}")).ok()
        }
    }
}

/// For an app that isn't started by its notifications: its window comes to the front, and without
/// one it is opened. Some that send notifications can't be: Windows only knows their name.
fn show(app: &str) {
    if let Some(window) = window_of(app) {
        system::activate(window);
        return;
    }
    let place = format!("shell:AppsFolder\\{app}");
    // SAFETY: a string that outlives the call.
    match unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(&place), None) } {
        Ok(_) => system::open(place),
        Err(error) => log::info!("{app} sent a notification and can't be opened: {error}"),
    }
}

fn window_of(app: &str) -> Option<HWND> {
    let its = |window: &HWND| apps::identity_of(*window).1.is_some_and(|id| id.eq_ignore_ascii_case(app));
    apps::open_windows().into_iter().find(its)
}

fn endpoint<T: Interface>() -> Result<T> {
    let mut endpoint = std::ptr::null_mut();
    // SAFETY: Windows' own object, of the interface it was asked for; the endpoint is owned from
    // here on. The flag is `CLSCTX_ENABLE_CLOAKING`, as Windows itself asks.
    unsafe {
        let platform: IPlatform = CoCreateInstance(&PLATFORM, None, CLSCTX_LOCAL_SERVER | CLSCTX(0x10_0000))?;
        platform.PresentationEndpoint(&mut endpoint).ok()?;
        IUnknown::from_raw(endpoint).cast()
    }
}

/// Tells an app that runs, whose own code waits for it. It gets the input as an object of ours.
fn report(app: &str, id: u32, arguments: &str, input: &[(String, String)]) -> Result<ValueSet> {
    let (app, arguments, set) = (HSTRING::from(app), HSTRING::from(arguments), ValueSet::new()?);
    for (key, value) in input {
        set.Insert(&HSTRING::from(key), &PropertyValue::CreateString(&HSTRING::from(value))?)?;
    }
    // SAFETY: strings and a set that outlive the call.
    unsafe {
        let endpoint = endpoint::<IReport>()?;
        endpoint.ReportWithInput(PCWSTR(app.as_ptr()), id, CLICKED, HRESULT(0), PCWSTR(arguments.as_ptr()), set.as_raw()).ok()?;
    }
    Ok(set)
}

#[derive(Debug)]
enum Started {
    ByWindows,
    ByClass,
}

/// Starts an app the way it asked to be started for this. Windows does that itself for those of its
/// Store and most others. For some it only finds the class they registered; calling that is documented.
fn activate(app: &str, arguments: &str, kind: &str, input: &[(String, String)]) -> Result<Started> {
    let (app, arguments, kind) = (HSTRING::from(app), HSTRING::from(arguments), HSTRING::from(kind));
    let set: IPropertySet = ValueSet::new()?.cast()?;
    let words: Vec<HSTRING> = input.iter().flat_map(|(k, v)| [k, v]).map(HSTRING::from).collect();
    let input: IVectorView<HSTRING> = words.clone().into();
    // An empty one is a null pointer, which is what Windows expects for it.
    // SAFETY: an `HSTRING` is that one pointer; it is lent for the call.
    let raw = |text: &HSTRING| unsafe { std::mem::transmute_copy::<HSTRING, *mut c_void>(text) };
    // SAFETY: Windows' own object, of the interface it was asked for; everything outlives the call.
    unsafe {
        let router: IActivator = RoActivateInstance(h!("Windows.Internal.Notifications.ToastActivatorSwitch"))?.cast()?;
        let done = router.Activate(raw(&app), raw(&arguments), raw(&kind), set.as_raw(), input.as_raw()).ok();
        let Err(refused) = done else { return Ok(Started::ByWindows) };
        let class = set.Lookup(h!("CustomActivatorId")).map_err(|_| refused)?.cast::<IPropertyValue>()?.GetString()?;
        let callback: INotificationActivationCallback = CoCreateInstance(&CLSIDFromString(&class)?, None, CLSCTX_LOCAL_SERVER)?;
        let text = |text: &HSTRING| PCWSTR(text.as_ptr());
        let input: Vec<_> =
            words.chunks_exact(2).map(|pair| NOTIFICATION_USER_INPUT_DATA { Key: text(&pair[0]), Value: text(&pair[1]) }).collect();
        callback.Activate(&app, &arguments, &input).map(|()| Started::ByClass)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_an_app_sent_becomes_a_click_buttons_and_a_field() {
        let offer = Offer::read(
            r#"<toast launch="chat=7&amp;at=3"><visual><binding template="ToastGeneric"><text>Maya</text></binding></visual><actions>
            <input id="words" type="text" placeHolderContent="Reply"/><input id="when" type="selection" defaultInput="5"><selection id="5" content="5 min"/></input>
            <action content="Send" arguments="reply=7" activationType="background" hint-inputId="words"/>
            <action content="" imageUri="like.png" hint-toolTip="Like" arguments="like=7" activationType="background"/>
            <action content="" imageUri="x.png" arguments="x"/>
            <action content="ms-resource:Later" arguments="later"/>
            <action content="Snooze" arguments="snooze" activationType="system" hint-inputId="when"/>
            <action content="Close" arguments="dismiss" activationType="system"/>
            <action content="On the web" arguments="https://example.com/7" activationType="protocol"/></actions></toast>"#,
        )
        .expect("read");
        let call = |how, what: &str| Call { how, what: what.into() };
        assert_eq!(offer.click, call(How::Front, "chat=7&at=3"));
        let button = |label: &str, sends, call| Button { label: label.into(), sends, call };
        assert_eq!(
            offer.buttons,
            [
                button("Send", true, call(How::Back, "reply=7")),
                button("Like", false, call(How::Back, "like=7")),
                button("Close", false, call(How::Away, "dismiss")),
                button("On the web", false, call(How::Link, "https://example.com/7")),
            ]
        );
        assert_eq!(offer.field.as_ref().map(|field| field.hint.as_str()), Some("Reply"));
        assert_eq!(offer.input("Yes!"), [("words".into(), "Yes!".into()), ("when".into(), "5".into())]);
    }

    #[test]
    fn one_without_anything_only_has_a_click() {
        let offer = Offer::read(r#"<toast><visual><binding template="ToastText01"><text id="1">Done</text></binding></visual></toast>"#);
        assert_eq!(offer, Some(Offer::default()));
        assert_eq!(Offer::read("not one"), None);
    }
}
