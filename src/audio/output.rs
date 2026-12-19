use super::decoder::Result;
use cpal::{
    Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};
use windows::Win32::{
    Foundation::{PROPERTYKEY, RPC_E_CHANGED_MODE},
    Media::Audio::{
        DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole, IMMDeviceEnumerator,
        IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator, eConsole, eRender,
    },
    System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoUninitialize,
    },
};
use windows_core::{ComObject, PCWSTR, implement};

pub const DEFAULT_DEVICE: &str = "default";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceEntry {
    pub id: String,
    pub label: String,
}

pub fn list_devices() -> Vec<String> {
    let Ok(devices) = cpal::default_host().output_devices() else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for device in devices {
        if let Ok(name) = device.name() {
            let trimmed = name.trim();
            if !trimmed.is_empty() && !names.iter().any(|existing| existing == trimmed) {
                names.push(trimmed.to_owned());
            }
        }
    }
    names
}

pub fn default_device_name() -> Option<String> {
    let device = cpal::default_host().default_output_device()?;
    let name = device.name().ok()?;
    let trimmed = name.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub fn has_device(name: &str) -> bool {
    find_device(name).is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceAction {
    None,
    SwitchToPreferred,
    SwitchToDefault,
}

pub fn reconcile_action(
    preferred: &str,
    current_device: &str,
    fell_back: bool,
    default_device: Option<&str>,
    preferred_available: bool,
) -> DeviceAction {
    if preferred == DEFAULT_DEVICE {
        if default_device.is_some_and(|def| def != current_device) {
            return DeviceAction::SwitchToDefault;
        }
        return DeviceAction::None;
    }
    if fell_back {
        if preferred_available {
            return DeviceAction::SwitchToPreferred;
        }
        if default_device.is_some_and(|def| def != current_device) {
            return DeviceAction::SwitchToDefault;
        }
    }
    DeviceAction::None
}

#[implement(IMMNotificationClient)]
struct DeviceCallback {
    notify: Box<dyn Fn() + Send + Sync>,
}

impl IMMNotificationClient_Impl for DeviceCallback_Impl {
    fn OnDeviceStateChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        dwnewstate: DEVICE_STATE,
    ) -> windows_core::Result<()> {
        if dwnewstate == DEVICE_STATE_ACTIVE {
            (self.notify)();
        }
        Ok(())
    }

    fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> windows_core::Result<()> {
        (self.notify)();
        Ok(())
    }

    fn OnDeviceRemoved(&self, _pwstrdeviceid: &PCWSTR) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _pwstrdefaultdeviceid: &PCWSTR,
    ) -> windows_core::Result<()> {
        if flow == eRender && role == eConsole {
            (self.notify)();
        }
        Ok(())
    }

    fn OnPropertyValueChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _key: &PROPERTYKEY,
    ) -> windows_core::Result<()> {
        Ok(())
    }
}

pub struct DeviceWatcher {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
    com_initialized: bool,
}

impl DeviceWatcher {
    pub fn start(notify: impl Fn() + Send + Sync + 'static) -> Option<Self> {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let com_initialized = if hr.is_ok() {
                true
            } else if hr == RPC_E_CHANGED_MODE {
                false
            } else {
                return None;
            };
            let enumerator: IMMDeviceEnumerator =
                match CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) {
                    Ok(enumerator) => enumerator,
                    Err(_) => {
                        if com_initialized {
                            CoUninitialize();
                        }
                        return None;
                    }
                };
            let callback = ComObject::new(DeviceCallback {
                notify: Box::new(notify),
            });
            let client: IMMNotificationClient = callback.to_interface();
            if enumerator
                .RegisterEndpointNotificationCallback(&client)
                .is_err()
            {
                if com_initialized {
                    CoUninitialize();
                }
                return None;
            }
            Some(Self {
                enumerator,
                client,
                com_initialized,
            })
        }
    }
}

impl Drop for DeviceWatcher {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .enumerator
                .UnregisterEndpointNotificationCallback(&self.client);
            if self.com_initialized {
                CoUninitialize();
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct DeviceLabels {
    pub windows_default: String,
    pub windows_default_in_use: String,
    pub switching_to_default: String,
    pub disconnected: String,
}

impl Default for DeviceLabels {
    fn default() -> Self {
        Self {
            windows_default: "Windows Default".into(),
            windows_default_in_use: "Windows Default (In Use)".into(),
            switching_to_default: "{name} (Using Default)".into(),
            disconnected: "{name} (Disconnected)".into(),
        }
    }
}

pub fn menu_entries(
    preferred: &str,
    available: &[String],
    fell_back: bool,
    labels: &DeviceLabels,
) -> Vec<DeviceEntry> {
    let mut entries = Vec::with_capacity(available.len() + 2);
    let default_label = if preferred == DEFAULT_DEVICE {
        format!("✓ {}", labels.windows_default)
    } else if fell_back {
        format!("  {}", labels.windows_default_in_use)
    } else {
        format!("  {}", labels.windows_default)
    };
    entries.push(DeviceEntry {
        id: DEFAULT_DEVICE.to_owned(),
        label: default_label,
    });

    let mut found_preferred = preferred == DEFAULT_DEVICE;
    for name in available {
        let label = if name == preferred {
            found_preferred = true;
            if fell_back {
                format!("✓ {}", labels.switching_to_default.replace("{name}", name))
            } else {
                format!("✓ {name}")
            }
        } else {
            format!("  {name}")
        };
        entries.push(DeviceEntry {
            id: name.clone(),
            label,
        });
    }

    if !found_preferred {
        entries.push(DeviceEntry {
            id: preferred.to_owned(),
            label: format!("✓ {}", labels.disconnected.replace("{name}", preferred)),
        });
    }
    entries
}

struct Frame {
    epoch: u32,
    stereo: [f32; 2],
}

// Owned by the callback. Start cached tracks and replacement devices at full correction.
#[derive(Default)]
struct GainRamp {
    current: f32,
    target: f32,
    step: f32,
    left: u32,
}

impl GainRamp {
    fn next(&mut self, target: f32, rate: u32) -> f32 {
        if self.target != target {
            if self.target == 0. {
                self.current = target;
            } else {
                self.left = (rate / 2).max(1);
                self.step = (target - self.current) / self.left as f32;
            }
            self.target = target;
        }
        if self.left > 0 {
            self.left -= 1;
            // Avoid accumulating rounding error and jumping on the last frame.
            self.current = self.target - self.left as f32 * self.step;
        }
        self.current
    }
}

struct Controls {
    epoch: AtomicU32,
    playing: AtomicBool,
    volume: AtomicU32,
    normalization: AtomicU32,
    failed: AtomicBool,
}

pub struct Output {
    _stream: Stream,
    controls: Arc<Controls>,
    producer: Producer<Frame>,
    pub rate: u32,
    pub device_name: String,
}

impl Output {
    pub fn open(preferred: &str) -> Result<(Self, bool)> {
        if preferred != DEFAULT_DEVICE
            && let Some(device) = find_device(preferred)
            && let Ok(output) = Self::open_device(device)
        {
            return Ok((output, false));
        }
        let output = Self::open_default()?;
        Ok((output, preferred != DEFAULT_DEVICE))
    }

    pub fn open_default() -> Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("err.audio_no_default_device")?;
        Self::open_device(device)
    }

    fn open_device(device: Device) -> Result<Self> {
        let device_name = device
            .name()
            .map(|n| n.trim().to_owned())
            .unwrap_or_default();
        let supported = device.default_output_config()?;
        let config = supported.config();
        let rate = config.sample_rate.0;
        let (producer, consumer) = RingBuffer::new((rate / 20) as usize);
        let controls = Arc::new(Controls {
            epoch: AtomicU32::new(0),
            playing: AtomicBool::new(false),
            volume: AtomicU32::new(0),
            normalization: AtomicU32::new(1f32.to_bits()),
            failed: AtomicBool::new(false),
        });
        let stream = match supported.sample_format() {
            SampleFormat::F32 => stream::<f32>(&device, &config, consumer, controls.clone())?,
            SampleFormat::I16 => stream::<i16>(&device, &config, consumer, controls.clone())?,
            SampleFormat::I32 => stream::<i32>(&device, &config, consumer, controls.clone())?,
            SampleFormat::U16 => stream::<u16>(&device, &config, consumer, controls.clone())?,
            _ => return Err("err.audio_unsupported_format".into()),
        };
        stream.play()?;
        Ok(Self {
            _stream: stream,
            controls,
            producer,
            rate,
            device_name,
        })
    }

    pub fn set_playing(&self, playing: bool) {
        self.controls.playing.store(playing, Ordering::Release);
    }
    pub fn normalize(&self, gain: f32) {
        self.controls
            .normalization
            .store(gain.to_bits(), Ordering::Relaxed);
    }
    pub fn volume(&self, percent: u32) {
        self.controls.volume.store(percent, Ordering::Relaxed);
    }
    pub fn failed(&self) -> bool {
        self.controls.failed.load(Ordering::Acquire)
    }
    pub fn discard(&self) {
        self.controls.epoch.fetch_add(1, Ordering::Release);
    }
    pub fn queued(&self) -> usize {
        self.producer.buffer().capacity() - self.producer.slots()
    }
    pub fn write(&mut self, samples: &[f32]) -> usize {
        let epoch = self.controls.epoch.load(Ordering::Relaxed);
        let count = self.producer.slots().min(samples.len() / 2);
        for pair in samples[..2 * count].as_chunks::<2>().0 {
            let _ = self.producer.push(Frame {
                epoch,
                stereo: *pair,
            });
        }
        count
    }
}

fn find_device(name: &str) -> Option<Device> {
    let mut devices = cpal::default_host().output_devices().ok()?;
    devices.find(|device| {
        device
            .name()
            .ok()
            .is_some_and(|candidate| candidate.trim() == name)
    })
}

fn stream<T: SizedSample + FromSample<f32>>(
    device: &Device,
    config: &StreamConfig,
    mut ring: Consumer<Frame>,
    ctl: Arc<Controls>,
) -> Result<Stream> {
    let channels = config.channels as usize;
    let errors = ctl.clone();
    let rate = config.sample_rate.0;
    let mut ramp = GainRamp::default();
    Ok(device.build_output_stream(
        config,
        move |data: &mut [T], _| {
            data.fill(T::EQUILIBRIUM);
            let epoch = ctl.epoch.load(Ordering::Acquire);
            // Only the consumer can discard queued samples. Never discard a newer epoch.
            while ring.peek().is_ok_and(|f| f.epoch != epoch) {
                if ctl.epoch.load(Ordering::Acquire) != epoch {
                    return;
                }
                let _ = ring.pop();
            }
            if !ctl.playing.load(Ordering::Acquire) {
                return;
            }
            let volume = ctl.volume.load(Ordering::Relaxed) as f32 / 100.;
            let target = f32::from_bits(ctl.normalization.load(Ordering::Relaxed));
            for frame in data.chunks_exact_mut(channels) {
                if !ring.peek().is_ok_and(|f| f.epoch == epoch) {
                    break;
                }
                let Ok(Frame { stereo: [l, r], .. }) = ring.pop() else {
                    break;
                };
                let gain = volume * ramp.next(target, rate);
                if channels == 1 {
                    frame[0] = T::from_sample(((l + r) * 0.5 * gain).clamp(-1., 1.));
                } else {
                    frame[0] = T::from_sample((l * gain).clamp(-1., 1.));
                    frame[1] = T::from_sample((r * gain).clamp(-1., 1.));
                }
            }
        },
        move |_| errors.failed.store(true, Ordering::Release),
        None,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gain_changes_over_half_a_second_and_can_reverse() {
        let mut ramp = GainRamp::default();
        assert_eq!(ramp.next(0.5, 8), 0.5);
        assert_eq!(ramp.next(1., 8), 0.625);
        assert_eq!(ramp.next(1., 8), 0.75);
        for _ in 0..4 {
            ramp.next(0.5, 8);
        }
        assert_eq!(ramp.current, 0.5);
        assert_eq!(ramp.next(1., 8) * 0., 0.);
    }

    #[test]
    fn normalization_ramp_is_smooth_at_high_sample_rates() {
        for rate in [44100, 48000, 96000, 192000] {
            let mut ramp = GainRamp::default();
            let mut last = ramp.next(1., rate);
            for target in [1.002, 0.3, 1.] {
                let step = (target - last) / (rate / 2) as f32;
                for _ in 0..rate / 2 {
                    let value = ramp.next(target, rate);
                    assert!((value - last - step).abs() < 0.0000003);
                    last = value;
                }
                assert_eq!(last, target);
            }
        }
    }

    #[test]
    fn menu_entries_mark_default_and_connected_preferred_device() {
        let available = vec!["Speakers".into(), "USB DAC".into()];
        let labels = DeviceLabels::default();

        let default_menu = menu_entries(DEFAULT_DEVICE, &available, false, &labels);
        assert_eq!(default_menu.len(), 3);
        assert_eq!(default_menu[0].id, DEFAULT_DEVICE);
        assert_eq!(default_menu[0].label, "✓ Windows Default");
        assert_eq!(default_menu[1].label, "  Speakers");
        assert_eq!(default_menu[2].label, "  USB DAC");

        let dac_menu = menu_entries("USB DAC", &available, false, &labels);
        assert_eq!(dac_menu.len(), 3);
        assert_eq!(dac_menu[0].label, "  Windows Default");
        assert_eq!(dac_menu[2].label, "✓ USB DAC");
    }

    #[test]
    fn menu_entries_keep_disconnected_preferred_device_while_showing_fallback() {
        let available = vec!["Speakers".into()];
        let labels = DeviceLabels::default();
        let fallback_menu = menu_entries("USB DAC", &available, true, &labels);
        assert_eq!(fallback_menu.len(), 3);
        assert_eq!(fallback_menu[0].label, "  Windows Default (In Use)");
        assert_eq!(fallback_menu[1].label, "  Speakers");
        assert_eq!(fallback_menu[2].id, "USB DAC");
        assert_eq!(fallback_menu[2].label, "✓ USB DAC (Disconnected)");
    }

    #[test]
    fn menu_entries_show_fallback_even_if_preferred_is_reconnected() {
        let available = vec!["Speakers".into(), "USB DAC".into()];
        let labels = DeviceLabels::default();
        let fallback_menu = menu_entries("USB DAC", &available, true, &labels);
        assert_eq!(fallback_menu.len(), 3);
        assert_eq!(fallback_menu[0].label, "  Windows Default (In Use)");
        assert_eq!(fallback_menu[2].label, "✓ USB DAC (Using Default)");
    }

    #[test]
    fn reconcile_follows_windows_default_when_default_is_preferred() {
        assert_eq!(
            reconcile_action(DEFAULT_DEVICE, "Monitor", false, Some("Headphones"), false),
            DeviceAction::SwitchToDefault
        );
        assert_eq!(
            reconcile_action(
                DEFAULT_DEVICE,
                "Headphones",
                false,
                Some("Headphones"),
                false
            ),
            DeviceAction::None
        );
        assert_eq!(
            reconcile_action(DEFAULT_DEVICE, "Monitor", false, None, false),
            DeviceAction::None
        );
    }

    #[test]
    fn reconcile_restores_preferred_device_when_reconnected_during_fallback() {
        assert_eq!(
            reconcile_action("USB DAC", "Monitor", true, Some("Monitor"), true),
            DeviceAction::SwitchToPreferred
        );
        // While still disconnected, follow changes to the Windows default device.
        assert_eq!(
            reconcile_action("USB DAC", "Monitor", true, Some("Speakers"), false),
            DeviceAction::SwitchToDefault
        );
        assert_eq!(
            reconcile_action("USB DAC", "Monitor", true, Some("Monitor"), false),
            DeviceAction::None
        );
    }

    #[test]
    fn reconcile_ignores_default_changes_when_preferred_device_is_active() {
        assert_eq!(
            reconcile_action("USB DAC", "USB DAC", false, Some("Headphones"), true),
            DeviceAction::None
        );
    }
}
