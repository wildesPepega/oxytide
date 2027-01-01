//! Puts text on the clipboard of Wayland while another window has the focus.
//!
//! The usual way needs the focus: a text that is ready only after the listener went to another window is dropped
//! without an error. `ext-data-control` needs none. GNOME and sandboxes do not offer it.

use std::fs::File;
use std::io::Write;

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_registry, wl_seat::WlSeat};
use wayland_client::{delegate_noop, event_created_child, Connection, Dispatch, QueueHandle};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_device_v1::{self, ExtDataControlDeviceV1};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_manager_v1::ExtDataControlManagerV1;
use wayland_protocols::ext::data_control::v1::client::ext_data_control_offer_v1::ExtDataControlOfferV1;
use wayland_protocols::ext::data_control::v1::client::ext_data_control_source_v1::{self, ExtDataControlSourceV1};

const TEXT_TYPES: [&str; 5] = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "STRING", "TEXT"];

struct Offer {
    text: String,
    is_over: bool,
}

/// Returns when the text is on the clipboard. A thread hands it out until something else is copied.
pub fn offer(text: String) -> Result<(), String> {
    let connection = Connection::connect_to_env().map_err(|e| e.to_string())?;
    let (globals, mut queue) = registry_queue_init::<Offer>(&connection).map_err(|e| e.to_string())?;
    let handle = queue.handle();
    let manager: ExtDataControlManagerV1 = globals.bind(&handle, 1..=1, ()).map_err(|e| format!("the compositor has no ext-data-control: {e}"))?;
    let seat: WlSeat = globals.bind(&handle, 1..=1, ()).map_err(|e| e.to_string())?;
    let device = manager.get_data_device(&seat, &handle, ());
    let source = manager.create_data_source(&handle, ());
    for kind in TEXT_TYPES {
        source.offer(kind.into());
    }
    device.set_selection(Some(&source));
    let mut offer = Offer { text, is_over: false };
    queue.roundtrip(&mut offer).map_err(|e| e.to_string())?;
    let hand_out = move || while !offer.is_over && queue.blocking_dispatch(&mut offer).is_ok() {};
    std::thread::Builder::new().name("clipboard".into()).spawn(hand_out).map_err(|e| e.to_string())?;
    Ok(())
}

impl Dispatch<ExtDataControlSourceV1, ()> for Offer {
    fn event(offer: &mut Self, _: &ExtDataControlSourceV1, event: ext_data_control_source_v1::Event, (): &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            ext_data_control_source_v1::Event::Send { fd, .. } => {
                if let Err(e) = File::from(fd).write_all(offer.text.as_bytes()) {
                    log::debug!("nobody took the copied text: {e}");
                }
            }
            ext_data_control_source_v1::Event::Cancelled => offer.is_over = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtDataControlDeviceV1, ()> for Offer {
    fn event(offer: &mut Self, _: &ExtDataControlDeviceV1, event: ext_data_control_device_v1::Event, (): &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            ext_data_control_device_v1::Event::DataOffer { id } => id.destroy(),
            ext_data_control_device_v1::Event::Finished => offer.is_over = true,
            _ => {}
        }
    }

    event_created_child!(Self, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, ()),
    ]);
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Offer {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

delegate_noop!(Offer: ExtDataControlManagerV1);
delegate_noop!(Offer: ignore WlSeat);
delegate_noop!(Offer: ignore ExtDataControlOfferV1);

#[cfg(test)]
mod tests {
    /// It changes the clipboard of the desktop it runs on.
    #[test]
    #[ignore = "needs a Wayland compositor with ext-data-control"]
    fn text_is_offered_without_a_window() {
        super::offer("https://example.org/a-link".into()).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
}
