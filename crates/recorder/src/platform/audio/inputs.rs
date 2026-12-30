//! Discover active recording endpoints without opening any audio streams.
use super::Apartment;
use anyhow::{Result, ensure};
use reclip_core::MicrophoneDevice;
use wasapi::{Device, DeviceEnumerator, DeviceState, Direction};

pub fn devices() -> Result<Vec<MicrophoneDevice>> {
    let _apartment = Apartment::enter()?;
    let inputs = DeviceEnumerator::new()?.get_device_collection(Direction::Capture)?;
    let mut list = Vec::new();
    for index in 0..inputs.get_nbr_devices()? {
        // A device can disappear between enumeration and reading its properties.
        let Ok(device) = inputs.get_device_at_index(index) else {
            continue;
        };
        let Ok(id) = device.get_id() else {
            continue;
        };
        let name = device
            .get_friendlyname()
            .or_else(|_| device.get_interface_friendlyname())
            .ok()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "Microphone".into());
        list.push(MicrophoneDevice { id, name });
    }
    label_inputs(&mut list);
    Ok(list)
}

// Two identical headsets can have the same label. Keep numbering stable
// across refreshes even if Windows changes the enumeration order.
fn label_inputs(list: &mut [MicrophoneDevice]) {
    list.sort_unstable_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    for group in list.chunk_by_mut(|a, b| a.name == b.name) {
        if group.len() > 1 {
            for (index, input) in group.iter_mut().enumerate() {
                input.name = format!("{} · {}", input.name, index + 1);
            }
        }
    }
}

pub(super) fn selected(id: &str) -> Result<Device> {
    // Device IDs are opaque. A stale or hand-edited setting could point at a
    // render endpoint, which WASAPI would otherwise treat as output loopback.
    ensure!(
        !id.is_empty() && !id.contains('\0'),
        "Invalid microphone ID"
    );
    let input = DeviceEnumerator::new()?.get_device(id)?;
    ensure!(
        input.get_direction() == Direction::Capture
            && input.get_state()? == DeviceState::Active
            && input.get_id()? == id,
        "Microphone disconnected"
    );
    Ok(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_names_do_not_determine_device_identity() {
        let input = |id: &str, name: &str| MicrophoneDevice {
            id: id.into(),
            name: name.into(),
        };
        let mut list = [input("b", "USB"), input("c", "Desk"), input("a", "USB")];
        label_inputs(&mut list);
        assert_eq!(list[0].name, "Desk");
        assert_eq!(list[1].id, "a");
        assert_eq!(list[1].name, "USB · 1");
        assert_eq!(list[2].id, "b");
        assert_eq!(list[2].name, "USB · 2");
    }

    #[test]
    #[ignore = "requires active Windows playback and capture devices"]
    fn selected_input_rejects_output_and_invalid_ids() {
        let list = devices().unwrap();
        assert!(!list.is_empty());
        let _apartment = Apartment::enter().unwrap();
        for input in list {
            let device = selected(&input.id).unwrap();
            assert_eq!(device.get_id().unwrap(), input.id);
            assert!(selected(&format!("{}\0truncated", input.id)).is_err());
        }
        let output = DeviceEnumerator::new()
            .unwrap()
            .get_default_device(Direction::Render)
            .unwrap();
        assert!(selected(&output.get_id().unwrap()).is_err());
        assert!(selected("").is_err());
        assert!(selected("unknown endpoint").is_err());
    }
}
