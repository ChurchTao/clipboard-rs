// Both data-control versions use the same offer, source and device lifecycle.
use super::*;
use wayland_client::{delegate_noop, event_created_child, Dispatch};

pub(super) trait Device {
	fn replace(&self, data: Data, primary: bool, qh: &QueueHandle<State>);
}
pub(super) trait ReadOffer {
	fn receive(&self, mime: String, fd: BorrowedFd<'_>);
	fn destroy(&self);
}
macro_rules! protocol {
    ($module:ident, $manager:ty, $device:ty, $source:ty, $offer:ty, $opcode:path) => {
        mod $module {
            use super::*;
            type Manager = $manager;
            type NativeDevice = $device;
            type Source = $source;
            type Offer = $offer;

            pub(super) fn bind(registry: &WlRegistry, global: (u32, u32), seat: &WlSeat, qh: &QueueHandle<State>) -> Box<dyn Device> {
                let manager = registry.bind::<Manager, _, _>(global.0, global.1.min(Manager::interface().version), qh, ());
                let device = manager.get_data_device(seat, qh, ());
                Box::new((manager, device))
            }
            impl Device for (Manager, NativeDevice) {
                fn replace(&self, data: Data, primary: bool, qh: &QueueHandle<State>) {
                    let source = (!data.is_empty()).then(|| {
                        let source = self.0.create_data_source(qh, data);
                        for name in source.data::<Data>().unwrap().keys() {
                            source.offer(name.clone());
                        }
                        source
                    });
                    if primary { self.1.set_primary_selection(source.as_ref()); }
                    else { self.1.set_selection(source.as_ref()); }
                }
            }
            delegate_noop!(State: ignore Manager);
            impl ReadOffer for Offer {
                fn receive(&self, mime: String, fd: BorrowedFd<'_>) { self.receive(mime,fd); }
                fn destroy(&self) { self.destroy(); }
            }
            impl Dispatch<Offer, ()> for State {
                fn event(state: &mut Self, offer: &Offer, event: <Offer as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
                    type Event = <Offer as Proxy>::Event;
                    if let Event::Offer {mime_type} = event {
                        if let Some(types) = state.pending.get_mut(&offer.id()) { types.push(mime_type); }
                    }
                }
            }
            impl Dispatch<NativeDevice, ()> for State {
                event_created_child!(State, NativeDevice, [$opcode => (Offer, ())]);
                fn event(state: &mut Self, device: &NativeDevice, event: <NativeDevice as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
                    type Event = <NativeDevice as Proxy>::Event;
                    let (primary, offer) = match event {
                        Event::DataOffer { id } => { state.pending.insert(id.id(), Vec::new()); return; }
                        Event::Finished => { device.destroy(); state.finished = true; return; }
                        Event::Selection { id } => (false,id),
                        Event::PrimarySelection { id } => (true,id),
                        _ => return,
                    };
                    let next = offer.map(|o| {
                        let types = state.pending.remove(&o.id()).unwrap_or_default();
                        (Box::new(o) as Box<dyn ReadOffer>,types)
                    });
                    if primary == state.primary {
                        if let Some((old,_)) = state.offer.take() { old.destroy(); }
                        state.offer = next;
                        state.revision = state.revision.wrapping_add(1);
                        if let Some(p) = state.listener.upgrade() { p.notify(); }
                    } else if let Some((other,_)) = next { other.destroy(); }
                }
            }
            impl Dispatch<Source, Data> for State {
                fn event(state: &mut Self, source: &Source, event: <Source as Proxy>::Event, data: &Data, _: &Connection, _: &QueueHandle<Self>) {
                    type Event = <Source as Proxy>::Event;
                    match event {
                        Event::Cancelled => source.destroy(),
                        Event::Send {mime_type,fd} => {
                            if let Some(bytes) = data.get(&mime_type) { state.send(fd,bytes.clone()); }
                        }
                        _ => (),
                    }
                }
            }
        }
    }
}
use wayland_protocols::ext::data_control::v1::client as ext;
use wayland_protocols_wlr::data_control::v1::client as wlr;
protocol!(
	standard,
	ext::ext_data_control_manager_v1::ExtDataControlManagerV1,
	ext::ext_data_control_device_v1::ExtDataControlDeviceV1,
	ext::ext_data_control_source_v1::ExtDataControlSourceV1,
	ext::ext_data_control_offer_v1::ExtDataControlOfferV1,
	ext::ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE
);
protocol!(
	legacy,
	wlr::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
	wlr::zwlr_data_control_device_v1::ZwlrDataControlDeviceV1,
	wlr::zwlr_data_control_source_v1::ZwlrDataControlSourceV1,
	wlr::zwlr_data_control_offer_v1::ZwlrDataControlOfferV1,
	wlr::zwlr_data_control_device_v1::EVT_DATA_OFFER_OPCODE
);

pub(super) fn bind(
	s: &State,
	registry: &WlRegistry,
	seat: &WlSeat,
	qh: &QueueHandle<State>,
) -> Result<Box<dyn Device>> {
	if let Some(&global) = s.managers.get("ext_data_control_manager_v1") {
		Ok(standard::bind(registry, global, seat, qh))
	} else if let Some(&global) = s.managers.get("zwlr_data_control_manager_v1") {
		Ok(legacy::bind(registry, global, seat, qh))
	} else {
		Err(ClipboardError::Unsupported(
			"compositor has no data-control protocol".into(),
		))
	}
}
