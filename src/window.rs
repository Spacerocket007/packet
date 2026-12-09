use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use anyhow::{Context, anyhow};
use ashpd::desktop::background::Background;
use ashpd::desktop::notification::NotificationProxy;
use formatx::formatx;
use futures_lite::StreamExt;
use gettextrs::{gettext, ngettext};
use gtk::gio::FILE_ATTRIBUTE_STANDARD_SIZE;
use gtk::glib::clone;
use gtk::{gdk, gio, glib};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::application::Application;
use crate::config::{APP_ID, PROFILE};
use crate::constants::packet_log_path;
use crate::dbus;
use crate::ext::MessageExt;
use crate::objects::{self, SendRequestState};
use crate::objects::{TransferState, UserAction};
use crate::plugins::{FileBasedPlugin, NautilusPlugin, Plugin};
use crate::utils::toast::add_toast;
use crate::utils::{SignalBlockGuard, is_url, strip_user_home_prefix, xdg_download_with_fallback};
use crate::{monitors, tokio_runtime, widgets};

#[derive(Debug)]
pub enum LoopingTaskHandle {
    Tokio(tokio::task::JoinHandle<()>),
    Glib(glib::JoinHandle<()>),
}

#[derive(Debug, Clone)]
pub struct ReceiveTransferCache {
    pub transfer_id: String,
    pub notification_id: String,
    pub state: objects::ReceiveTransferState,
    pub auto_decline_ctk: CancellationToken,
}

mod imp {
    use std::{
        cell::{Cell, RefCell},
        collections::HashMap,
        rc::Rc,
        sync::Arc,
    };

    use tokio::sync::Mutex;

    use crate::{ext::MessageExt, utils::remove_notification};

    use super::*;

    #[derive(gtk::CompositeTemplate, better_default::Default)]
    #[template(resource = "/io/github/spacerocket007/Packet/ui/window.ui")]
    pub struct Window {
        #[default(gio::Settings::new(APP_ID))]
        pub settings: gio::Settings,

        #[template_child]
        pub preferences_dialog: TemplateChild<adw::PreferencesDialog>,

        #[template_child]
        pub help_dialog: TemplateChild<adw::Dialog>,

        #[template_child]
        pub root_stack: TemplateChild<gtk::Stack>,

        #[template_child]
        pub rqs_error_copy_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub rqs_error_retry_button: TemplateChild<gtk::Button>,

        #[template_child]
        pub toast_overlay: TemplateChild<adw::ToastOverlay>,

        #[template_child]
        pub main_nav_view: TemplateChild<adw::NavigationView>,

        #[template_child]
        pub bottom_bar_image: TemplateChild<gtk::Image>,
        #[template_child]
        pub bottom_bar_title: TemplateChild<gtk::Label>,
        #[template_child]
        pub bottom_bar_caption: TemplateChild<gtk::Label>,
        #[template_child]
        pub bottom_bar_spacer: TemplateChild<adw::Bin>,
        #[template_child]
        pub bottom_bar_status: TemplateChild<gtk::Box>,
        #[template_child]
        pub bottom_bar_status_top: TemplateChild<gtk::Box>,
        #[template_child]
        pub bottom_bar_send_button: TemplateChild<gtk::Button>,

        #[template_child]
        pub device_name_entry: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub device_visibility_switch: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub static_port_expander: TemplateChild<adw::ExpanderRow>,
        #[template_child]
        pub static_port_entry: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub download_folder_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub download_folder_pick_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub offline_transfers_switch: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub prefer_direct_switch: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub fast_transfer_setup_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub fast_transfer_setup_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub packet_wifi_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub packet_wifi_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub run_in_background_switch: TemplateChild<adw::SwitchRow>,
        pub run_in_background_switch_handler_id: RefCell<Option<glib::SignalHandlerId>>,
        #[template_child]
        pub auto_start_switch: TemplateChild<adw::SwitchRow>,
        pub auto_start_switch_handler_id: RefCell<Option<glib::SignalHandlerId>>,
        #[template_child]
        pub nautilus_plugin_switch: TemplateChild<adw::SwitchRow>,
        pub nautilus_plugin_switch_handler_id: RefCell<Option<glib::SignalHandlerId>>,
        #[template_child]
        pub tray_icon_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub tray_icon_switch: TemplateChild<adw::SwitchRow>,

        #[template_child]
        pub main_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub main_nav_page: TemplateChild<adw::NavigationPage>,
        #[template_child]
        pub main_nav_content: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub main_add_files_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub main_share_text_button: TemplateChild<gtk::Button>,

        #[template_child]
        pub paste_text_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub clear_text_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub share_text_view: TemplateChild<gtk::TextView>,
        #[template_child]
        pub share_text_counter: TemplateChild<gtk::Label>,

        pub send_text: RefCell<Option<(String, rqs_lib::TextPayloadType)>>,

        #[template_child]
        pub manage_files_nav_content: TemplateChild<gtk::Box>,
        #[template_child]
        pub manage_files_header: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub manage_files_add_files_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub manage_files_listbox: TemplateChild<gtk::ListBox>,
        #[default(gio::ListStore::new::<gio::File>())]
        pub manage_files_model: gio::ListStore,

        #[template_child]
        pub select_recipients_dialog: TemplateChild<adw::Dialog>,
        #[template_child]
        pub select_recipient_refresh_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub recipient_listbox: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub loading_recipients_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub recipients_help_button: TemplateChild<gtk::LinkButton>,
        #[default(gio::ListStore::new::<SendRequestState>())]
        pub recipient_model: gio::ListStore,
        #[template_child]
        pub nearby_section: TemplateChild<gtk::Box>,
        #[template_child]
        pub nearby_flowbox: TemplateChild<gtk::FlowBox>,
        // Devices found nearby, shown as tiles on the main page (newest
        // first), and the one tapped before any file was chosen.
        pub nearby: RefCell<Vec<objects::EndpointInfo>>,
        pub pending_target: RefCell<Option<String>>,
        // The small Quick Send window opened from the tray icon.
        pub quick_send_window: RefCell<Option<adw::Window>>,
        pub quick_send_list: RefCell<Option<gtk::Box>>,
        pub quick_send_status: RefCell<Option<gtk::Label>>,
        // The COSMIC panel applet's popup is open: keep looking for devices.
        pub applet_searching: Cell<bool>,
        // What the applet shows per send: (id, text, progress, finished).
        pub api_transfers: RefCell<Vec<(String, String, f64, bool)>>,
        pub api_incoming: RefCell<Option<crate::dbus::Incoming>>,
        // The panel applet has talked to us: closing the window then hides
        // it to the panel instead of quitting.
        pub applet_seen: Cell<bool>,
        /// Sends still reaching the phone: their text counts the seconds.
        pub api_connecting: RefCell<std::collections::HashSet<String>>,
        pub api_connecting_timer: Cell<bool>,
        /// Sends from the panel whose files haven't started moving yet.
        pub api_unsent: RefCell<std::collections::HashSet<String>>,
        /// When the device search last (re)started.
        pub search_started: Cell<Option<std::time::Instant>>,
        /// Bumped by every dropdown open/close and send: only the latest
        /// delayed stop of the search may run.
        pub search_gen: Cell<u64>,
        /// Direct Wi-Fi needs its one-time setup (helper missing/outdated).
        pub setup_needed: Cell<bool>,
        pub setup_running: Cell<bool>,
        /// Told the user once this run that transfers fell back to Bluetooth.
        pub setup_notified: Cell<bool>,
        /// Sends from the panel, kept for one automatic retry when the phone
        /// couldn't be reached: send, retried already.
        pub quiet_sends: RefCell<std::collections::HashMap<String, (rqs_lib::SendInfo, bool)>>,
        /// Sends waiting to be tried again: the phone dropped the Bluetooth
        /// connection while setting up (it changes its Bluetooth address now
        /// and then, which cuts the connection). Tried once the phone shows
        /// up again: (the send, when it dropped).
        pub retry_wait:
            RefCell<std::collections::HashMap<String, (rqs_lib::SendInfo, std::time::Instant)>>,
        /// Sends whose slowness was explained already (once per send).
        pub slow_told: RefCell<std::collections::HashSet<String>>,
        /// The "Sending slowly" message open for a send, closed when it ends.
        pub slow_dialogs: RefCell<std::collections::HashMap<String, adw::AlertDialog>>,
        /// Packet's own Wi-Fi, while it's up (stops when dropped).
        pub packet_wifi: RefCell<Option<rqs_lib::hdl::PacketWifi>>,
        /// "Make it faster" (or a phone's setup for it), while it lasts.
        pub faster: RefCell<Option<crate::packet_wifi::Faster>>,
        pub faster_session: Cell<u64>,
        /// Devices found on Packet's own Wi-Fi: the same phone again, kept out
        /// of the device list.
        pub packet_wifi_ids: RefCell<std::collections::HashSet<String>>,
        #[template_child]
        pub hide_to_panel_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub bottom_bar_visibility_switch: TemplateChild<gtk::Switch>,

        pub send_transfers_id_cache: Arc<Mutex<HashMap<String, SendRequestState>>>, // id, state
        pub receive_transfer_cache: Arc<Mutex<Option<ReceiveTransferCache>>>,
        // "<phone> is connecting…", shown from the moment a phone taps this
        // device until the request with the PIN arrives.
        pub connecting_toast: RefCell<Option<adw::Toast>>,

        #[default(gio::NetworkMonitor::default())]
        pub network_monitor: gio::NetworkMonitor,
        pub dbus_system_conn: Rc<RefCell<Option<zbus::Connection>>>,
        // Would do unwrap_or_default anyways, so keeping it as just bool
        pub network_state: Rc<Cell<bool>>,
        pub bluetooth_state: Rc<Cell<bool>>,

        // FIXME: use this to receive network state on send/receive transfers, to cancel them
        // on connection loss
        pub network_state_sender: Arc<Mutex<Option<tokio::sync::broadcast::Sender<bool>>>>,

        // RQS State
        pub rqs: Arc<Mutex<Option<rqs_lib::RQS>>>,
        pub payload_sender: Arc<Mutex<Option<tokio::sync::mpsc::Sender<rqs_lib::SendInfo>>>>,
        pub ble_receiver: Arc<Mutex<Option<tokio::sync::broadcast::Receiver<()>>>>,
        pub mdns_discovery_broadcast_tx:
            Arc<Mutex<Option<tokio::sync::broadcast::Sender<rqs_lib::EndpointInfo>>>>,
        pub is_mdns_discovery_on: Rc<Cell<bool>>,

        pub looping_async_tasks: RefCell<Vec<LoopingTaskHandle>>,
        pub dbus_async_tasks: RefCell<Vec<LoopingTaskHandle>>,

        pub is_background_allowed: Cell<bool>,
        pub should_quit: Cell<bool>,

        pub is_recipients_dialog_opened: Cell<bool>,

        pub nautilus_plugin: NautilusPlugin,

        #[cfg(target_os = "linux")]
        pub tray_icon_handle: RefCell<Option<ksni::Handle<crate::tray::Tray>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Window {
        const NAME: &'static str = "Window";
        type Type = super::Window;
        type ParentType = adw::ApplicationWindow;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        // You must call `Widget`'s `init_template()` within `instance_init()`.
        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for Window {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();

            // Devel Profile
            if PROFILE == "Devel" {
                obj.add_css_class("devel");
            }

            // Load latest window state
            obj.load_window_size();
            obj.load_app_state();
            obj.setup_gactions();
            obj.setup_preferences();
            // No tray icon: on COSMIC the panel applet does that job.
            obj.setup_ui();
            obj.setup_connection_monitors();
            obj.setup_notification_actions_monitor();
            // A crash in an earlier run can leave Packet's Wi-Fi on (the
            // computer's own Wi-Fi paused) or the computer on a phone's
            // network: undo that first.
            tokio_runtime().spawn(rqs_lib::hdl::clean_up_previous_run());
            obj.setup_rqs_service();
            obj.request_background_at_start();
            obj.setup_dbus_api();
        }
    }

    impl WidgetImpl for Window {}
    impl WindowImpl for Window {
        // Save window state on delete event
        fn close_request(&self) -> glib::Propagation {
            if (self.applet_seen.get() || on_cosmic()) && !self.should_quit.get() {
                tracing::info!("Hiding Packet to the panel");
                self.obj().set_visible(false);
                return glib::Propagation::Stop;
            }
            // "Run in Background" is gone: closing quits, unless the window
            // goes to the COSMIC panel (above).

            tracing::debug!("GtkApplicationWindow<Window>::close");

            if let Err(err) = self.obj().save_window_size() {
                tracing::warn!("Failed to save window state, {}", &err);
            }
            if let Err(err) = self.obj().save_app_state() {
                tracing::warn!("Failed to save app state, {}", &err);
            }

            if let Some(cached_transfer) = self.receive_transfer_cache.blocking_lock().as_ref() {
                use rqs_lib::TransferState;
                match cached_transfer
                    .state
                    .event()
                    .unwrap()
                    .msg
                    .as_client_unchecked()
                    .state
                    .as_ref()
                    .unwrap_or(&TransferState::Initial)
                {
                    TransferState::Disconnected
                    | TransferState::Rejected
                    | TransferState::Cancelled
                    | TransferState::Finished => {}
                    _ => {
                        remove_notification(cached_transfer.notification_id.clone());
                    }
                }
            }

            // Packet's own Wi-Fi gives the computer its Wi-Fi back.
            if let Some(wifi) = self.packet_wifi.take() {
                drop(wifi);
            }

            // Abort all looping tasks before closing
            tracing::info!(
                rqs_tasks = self.looping_async_tasks.borrow().len(),
                dbus_tasks = self.dbus_async_tasks.borrow().len(),
                "Cancelling looping tasks"
            );
            while let Some(join_handle) = self.dbus_async_tasks.borrow_mut().pop() {
                match join_handle {
                    LoopingTaskHandle::Tokio(join_handle) => join_handle.abort(),
                    LoopingTaskHandle::Glib(join_handle) => join_handle.abort(),
                }
            }
            while let Some(join_handle) = self.looping_async_tasks.borrow_mut().pop() {
                match join_handle {
                    LoopingTaskHandle::Tokio(join_handle) => join_handle.abort(),
                    LoopingTaskHandle::Glib(join_handle) => join_handle.abort(),
                }
            }

            let (tx, rx) = std::sync::mpsc::channel::<()>();
            tokio_runtime().spawn(clone!(
                #[weak(rename_to = rqs)]
                self.rqs,
                async move {
                    tracing::info!("Stopping RQS service");
                    _ = tokio::time::timeout(std::time::Duration::from_secs(4), async {
                        let mut rqs_guard = rqs.lock().await;
                        if let Some(rqs) = rqs_guard.as_mut() {
                            rqs.stop().await;
                        }
                    })
                    .await;
                    _ = tx.send(());
                }
            ));
            // Quitting must always work, even with Bluetooth stuck.
            if rx.recv_timeout(std::time::Duration::from_secs(5)).is_err() {
                tracing::warn!("The service didn't stop in time; quitting anyway");
            }

            // Pass close request on to the parent
            self.parent_close_request()
        }
    }

    impl ApplicationWindowImpl for Window {}
    impl AdwApplicationWindowImpl for Window {}
}

glib::wrapper! {
    pub struct Window(ObjectSubclass<imp::Window>)
        @extends gtk::Widget, gtk::Window, gtk::ApplicationWindow, adw::ApplicationWindow,
        @implements gio::ActionGroup, gio::ActionMap, gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget,
        gtk::Native, gtk::Root, gtk::ShortcutManager;
}

impl Window {
    pub const MAX_TEXT_PAYLOAD_CHARS: i32 = 100_000;

    pub fn new(app: &Application) -> Self {
        glib::Object::builder().property("application", app).build()
    }

    fn save_window_size(&self) -> Result<(), glib::BoolError> {
        let imp = self.imp();

        let (width, height) = self.default_size();

        imp.settings.set_int("window-width", width)?;
        imp.settings.set_int("window-height", height)?;

        imp.settings
            .set_boolean("is-maximized", self.is_maximized())?;

        Ok(())
    }

    fn load_window_size(&self) {
        let imp = self.imp();

        let width = imp.settings.int("window-width");
        let height = imp.settings.int("window-height");
        let is_maximized = imp.settings.boolean("is-maximized");

        self.set_default_size(width, height);

        if is_maximized {
            self.maximize();
        }
    }

    fn save_app_state(&self) -> Result<(), glib::BoolError> {
        Ok(())
    }

    fn load_app_state(&self) {
        let imp = self.imp();
        if imp.settings.string("download-folder").is_empty() {
            imp.settings
                .set_string(
                    "download-folder",
                    xdg_download_with_fallback().to_str().unwrap(),
                )
                .unwrap();
        }

        imp.settings
            .bind(
                "enable-static-port",
                &imp.static_port_expander.get(),
                "enable-expansion",
            )
            .build();
        imp.static_port_entry
            .set_text(&imp.settings.int("static-port-number").to_string());
    }

    fn setup_gactions(&self) {
        let preferences_dialog = gio::ActionEntry::builder("preferences")
            .activate(move |win: &Self, _, _| {
                // The helper may have changed since the start (updated,
                // removed): check again so the Set Up row is right.
                win.update_fast_transfer_setup_row();
                win.imp()
                    .preferences_dialog
                    .present(win.root().and_downcast_ref::<adw::ApplicationWindow>());
            })
            .build();

        let received_files = gio::ActionEntry::builder("received-files")
            .activate(move |win: &Self, _, _| {
                // Open current download folder
                gtk::FileLauncher::new(Some(&gio::File::for_path(
                    win.imp().settings.string("download-folder"),
                )))
                .launch(
                    win.root().and_downcast::<adw::ApplicationWindow>().as_ref(),
                    None::<&gio::Cancellable>,
                    move |_| {},
                )
            })
            .build();

        let help_dialog = gio::ActionEntry::builder("help")
            .activate(move |win: &Self, _, _| {
                win.imp()
                    .help_dialog
                    .present(win.root().and_downcast_ref::<adw::ApplicationWindow>());
            })
            .build();

        let pick_download_folder = gio::ActionEntry::builder("pick-download-folder")
            .activate(move |win: &Self, _, _| {
                win.pick_download_folder();
            })
            .build();

        self.add_action_entries([
            preferences_dialog,
            received_files,
            help_dialog,
            pick_download_folder,
        ]);
    }

    pub(super) fn add_toast(&self, toast: adw::Toast) {
        let imp = self.imp();
        imp.toast_overlay.add_toast(toast);
    }

    fn get_device_name_state(&self) -> glib::GString {
        self.imp().settings.string("device-name")
    }

    fn set_device_name_state(&self, s: &str) -> Result<(), glib::BoolError> {
        self.imp().settings.set_string("device-name", s)
    }

    fn setup_preferences(&self) {
        let imp = self.imp();

        imp.device_visibility_switch
            .set_active(imp.settings.boolean("device-visibility"));
        imp.settings
            .bind(
                "device-visibility",
                &imp.device_visibility_switch.get(),
                "active",
            )
            .build();
        imp.settings
            .bind(
                "run-in-background",
                &imp.run_in_background_switch.get(),
                "active",
            )
            .build();
        imp.settings
            .bind("auto-start", &imp.auto_start_switch.get(), "active")
            .build();
        imp.settings
            .bind(
                "offline-transfers",
                &imp.offline_transfers_switch.get(),
                "active",
            )
            .build();
        imp.settings
            .bind(
                "prefer-direct-wifi",
                &imp.prefer_direct_switch.get(),
                "active",
            )
            .build();
        imp.settings
            .bind(
                "offline-transfers",
                &imp.prefer_direct_switch.get(),
                "sensitive",
            )
            .get_only()
            .build();
        imp.settings.connect_changed(
            Some("prefer-direct-wifi"),
            clone!(
                #[weak(rename_to = this)]
                self,
                move |settings, key| {
                    tracing::info!(
                        enabled = settings.boolean(key),
                        "Setting direct Wi-Fi preference"
                    );
                    this.restart_rqs_service();
                }
            ),
        );
        imp.settings.connect_changed(
            Some("offline-transfers"),
            clone!(
                #[weak(rename_to = this)]
                self,
                move |settings, key| {
                    tracing::info!(
                        enabled = settings.boolean(key),
                        "Setting transfers without a shared network"
                    );
                    this.update_fast_transfer_setup_row();
                    this.restart_rqs_service();
                }
            ),
        );
        imp.fast_transfer_setup_button.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |button| {
                this.present_fast_transfer_setup_dialog(button.upcast_ref());
            }
        ));
        imp.packet_wifi_button.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| {
                this.make_faster(None, false, None);
            }
        ));
        self.update_fast_transfer_setup_row();
        imp.settings
            .bind(
                "enable-nautilus-plugin",
                &imp.nautilus_plugin_switch.get(),
                "active",
            )
            .build();
        imp.settings
            .bind("enable-tray-icon", &imp.tray_icon_switch.get(), "active")
            .build();

        // TODO: The value of many preference options are only validated in the
        // UI, not outside of it.
        //
        // Incase the users modifies the setting value outside of the app to
        // something invalid, might want to take such a scenario into
        // consideration.
        //
        // For example the port value with non-numeric value, display name with
        // non-UTF8 bytes, etc.

        let device_name = &self.get_device_name_state();
        let device_name_entry = imp.device_name_entry.get();
        {
            if device_name.is_empty() {
                let device_name = whoami::devicename();
                device_name_entry.set_text(&device_name);
                // Can't use bind, since that's not the behaviour we want
                // We need to keep a state of entry widget before apply so
                // that we can restore the name to what's actually being used
                self.set_device_name_state(&device_name).unwrap();
            } else {
                device_name_entry.set_text(device_name);
            }
        }

        // The Nautilus integration is gone: take an installed plugin back out.
        if imp.settings.boolean("enable-nautilus-plugin") {
            _ = imp.settings.set_boolean("enable-nautilus-plugin", false);
            let plugin = imp.nautilus_plugin.clone();
            tokio_runtime().spawn_blocking(move || {
                _ = plugin
                    .uninstall_plugin()
                    .inspect_err(|err| tracing::warn!("Removing the Nautilus plugin: {err:#}"));
            });
        }

        let _signal_handle = imp.nautilus_plugin_switch.connect_active_notify(clone!(
            #[weak]
            imp,
            move |switch| {
                glib::spawn_future_local(clone!(
                    #[weak]
                    imp,
                    #[weak]
                    switch,
                    async move {
                        switch.set_sensitive(false);

                        let enable_plugin = switch.is_active();

                        tracing::info!(enable_plugin, "Setting Nautilus plugin state");

                        let plugin = imp.nautilus_plugin.clone();
                        let success = tokio_runtime()
                            .spawn_blocking(move || {
                                if enable_plugin {
                                    plugin.install_plugin()
                                } else {
                                    plugin.uninstall_plugin()
                                }
                            })
                            .await
                            .map_err(|err| anyhow::anyhow!(err))
                            .and_then(|it| it)
                            .inspect_err(|err| tracing::error!("{err:#}"))
                            .is_ok();

                        if enable_plugin {
                            if success {
                                imp.obj().present_plugin_success_dialog();
                            } else {
                                imp.obj().present_plugin_error_dialog(
                                        NautilusPlugin::help_install_dir(),
                                    );
                                {
                                    let _g = SignalBlockGuard::new(
                                        &switch,
                                        &imp.nautilus_plugin_switch_handler_id,
                                    );
                                    switch.set_active(false);
                                }
                            }
                        }

                        switch.set_sensitive(true);
                    }
                ));
            }
        ));
        imp.nautilus_plugin_switch_handler_id
            .replace(Some(_signal_handle));

        #[cfg(target_os = "linux")]
        imp.tray_icon_switch.connect_active_notify(clone!(
            #[weak]
            imp,
            move |switch| {
                glib::spawn_future_local(clone!(
                    #[weak]
                    imp,
                    #[weak]
                    switch,
                    async move {
                        switch.set_sensitive(false);

                        if switch.is_active() {
                            _ = imp.obj().enable_tray_icon().await;
                        } else {
                            imp.obj().disable_tray_icon().await;
                        }

                        switch.set_sensitive(true);
                    }
                ));
            }
        ));

        let _signal_handle = imp.run_in_background_switch.connect_active_notify(clone!(
            #[weak]
            imp,
            move |switch| {
                glib::spawn_future_local(clone!(
                    #[weak]
                    imp,
                    #[weak]
                    switch,
                    async move {
                        let is_run_in_background = switch.is_active();
                        tracing::info!(
                            is_active = is_run_in_background,
                            "Setting run in background"
                        );

                        if !is_run_in_background {
                            return;
                        };

                        switch.set_sensitive(false);

                        {
                            let is_run_in_background_allowed = imp
                                .obj()
                                .portal_request_background(None)
                                .await
                                .map(|it| it.run_in_background())
                                .unwrap_or_default();

                            if is_run_in_background && !is_run_in_background_allowed {
                                add_toast(
                                    imp.preferences_dialog.upcast_ref(),
                                    adw::Toast::new(&gettext(
                                        "Packet cannot run in the background",
                                    )),
                                );
                            }
                        }

                        switch.set_sensitive(true);
                    }
                ));
            }
        ));
        imp.run_in_background_switch_handler_id
            .replace(Some(_signal_handle));

        let _signal_handle = imp.auto_start_switch.connect_active_notify(clone!(
            #[weak]
            imp,
            move |switch| {
                glib::spawn_future_local(clone!(
                    #[weak]
                    imp,
                    #[weak]
                    switch,
                    async move {
                        switch.set_sensitive(false);

                        {
                            let is_auto_start = switch.is_active();
                            tracing::info!(is_active = is_auto_start, "Setting auto-start");

                            // Written directly instead of through the
                            // Background portal, which COSMIC doesn't answer.
                            let result = set_autostart(is_auto_start)
                                .inspect_err(|err| tracing::warn!("Setting auto-start: {err:#}"));

                            if is_auto_start && result.is_err() {
                                let _g = SignalBlockGuard::new(
                                    &*imp.auto_start_switch,
                                    &imp.auto_start_switch_handler_id,
                                );
                                _ = imp.settings.set_boolean("auto-start", false);
                                add_toast(
                                    imp.preferences_dialog.upcast_ref(),
                                    adw::Toast::new(&gettext("Packet cannot run at login")),
                                );
                            }
                        }

                        switch.set_sensitive(true);
                    }
                ));
            }
        ));
        imp.auto_start_switch_handler_id
            .replace(Some(_signal_handle));

        let prev_validation_state = Rc::new(Cell::new(None));
        let changed_signal_handle = Rc::new(RefCell::new(None));
        imp.device_name_entry.connect_apply(clone!(
            #[weak(rename_to = this)]
            self,
            #[weak]
            prev_validation_state,
            move |entry| {
                entry.remove_css_class("success");
                prev_validation_state.set(None);

                let device_name = entry.text();
                let is_name_already_set = this.get_device_name_state() == device_name;
                if !is_name_already_set {
                    tracing::info!(?device_name, "Setting device name");

                    {
                        let imp = this.imp();

                        // Since transfers from this device to other devices will be affected,
                        // we won't proceed if they exist
                        if this.is_no_file_being_send() {
                            imp.preferences_dialog.close();

                            this.set_device_name_state(&device_name).unwrap();

                            glib::spawn_future_local(clone!(
                                #[weak]
                                this,
                                #[weak]
                                imp,
                                async move {
                                    _ = this.restart_rqs_service().await;

                                    // Restart mDNS discovery if it was on before the RQS service restart
                                    this.start_mdns_discovery(Some(imp.is_mdns_discovery_on.get()));
                                }
                            ));
                        } else {
                            // Although this should be unreacable with the current design, since
                            // the dialog locks out the user during an ongoing transfer and
                            // the user can't open preferences whatsoever in that state

                            imp.device_name_entry.set_show_apply_button(false);
                            imp.device_name_entry
                                .set_text(&this.get_device_name_state());
                            imp.device_name_entry.set_show_apply_button(true);

                            tracing::debug!("Active transfers found, can't rename device name");

                            add_toast(
                                imp.preferences_dialog.upcast_ref(),
                                adw::Toast::new(&gettext(
                                    "Can't rename device during an active transfer",
                                )),
                            );
                        }
                    }

                    this.bottom_bar_status_indicator_ui_update(
                        this.imp().device_visibility_switch.is_active(),
                    );
                }
            }
        ));
        let _changed_signal_handle = imp.device_name_entry.connect_changed(clone!(
            #[strong]
            changed_signal_handle,
            #[strong]
            prev_validation_state,
            move |obj| {
                set_entry_validation_state(
                    &obj,
                    // Empty device names are not discoverable from other devices, they'll be
                    // filtered out as malformed.
                    !obj.text().trim().is_empty(),
                    &prev_validation_state,
                    changed_signal_handle.borrow().as_ref().unwrap(),
                );
            }
        ));
        *changed_signal_handle.as_ref().borrow_mut() = Some(_changed_signal_handle);

        /// `signal_handle` is the handle for the `changed` signal handler
        /// where this function should be called.
        ///
        /// Reset `prev_validation_state` to `None` in the `apply` signal.
        fn set_entry_validation_state(
            entry: &adw::EntryRow,
            is_valid: bool,
            prev_validation_state: &Rc<Cell<Option<bool>>>,
            signal_handle: &glib::signal::SignalHandlerId,
        ) {
            if is_valid {
                if prev_validation_state.get().is_none()
                    || !prev_validation_state.get().unwrap_or(true)
                {
                    // To emit `changed` only on valid/invalid state change,
                    // and not when the entry is valid and was valid previously
                    prev_validation_state.set(Some(true));

                    entry.add_css_class("success");
                    entry.remove_css_class("error");

                    entry.set_show_apply_button(true);
                    entry.block_signal(&signal_handle);
                    // `show-apply-button` becomes visible on `::changed` signal on
                    // the GtkText child of the AdwEntryRow, not the root widget itself.
                    // Hence, the GtkEditable delegate.
                    entry.delegate().unwrap().emit_by_name::<()>("changed", &[]);
                    entry.unblock_signal(&signal_handle);
                }
            } else {
                prev_validation_state.set(Some(false));

                entry.remove_css_class("success");
                entry.add_css_class("error");

                entry.set_show_apply_button(false);
            }
        }

        imp.static_port_expander
            .connect_enable_expansion_notify(clone!(
                #[weak]
                imp,
                move |obj| {
                    glib::spawn_future_local(clone!(
                        #[weak]
                        obj,
                        async move {
                            let port_number = imp.settings.int("static-port-number");
                            if obj.enables_expansion()
                                && Some(port_number as u32)
                                    != imp.rqs.lock().await.as_ref().unwrap().port_number
                            {
                                tracing::info!(port_number, "Setting custom static port");

                                // FIXME: maybe just make the widget insensitive
                                // for the duration of the service restart instead
                                imp.preferences_dialog.close();

                                _ = imp.obj().restart_rqs_service().await;
                            }
                        }
                    ));
                }
            ));

        let prev_validation_state = Rc::new(Cell::new(None));
        let changed_signal_handle = Rc::new(RefCell::new(None));
        imp.static_port_entry.connect_apply(clone!(
            #[weak]
            imp,
            #[weak]
            prev_validation_state,
            #[weak]
            changed_signal_handle,
            move |obj| {
                obj.remove_css_class("success");
                prev_validation_state.set(None);

                let port_number = {
                    let port_number = obj.text().as_str().parse::<u16>();
                    tracing::info!(?port_number, "Setting custom static port");

                    port_number.unwrap()
                };

                if port_scanner::local_port_available(port_number) {
                    imp.settings
                        .set_int("static-port-number", port_number.into())
                        .unwrap();

                    imp.preferences_dialog.close();

                    imp.obj().restart_rqs_service();
                }
                else if Some(port_number as u32) == imp.rqs.blocking_lock().as_ref().unwrap().port_number {
                    // Don't do anything if port is already set
                }
                else {
                    tracing::info!(port_number, "Port number isn't available");

                    // To prevent the apply button from showing after setting the text
                    obj.block_signal(&changed_signal_handle.borrow().as_ref().unwrap());
                    imp.static_port_entry.set_show_apply_button(false);
                    imp.static_port_entry
                        .set_text(&imp.settings.int("static-port-number").to_string());
                    imp.static_port_entry.set_show_apply_button(true);
                    obj.unblock_signal(&changed_signal_handle.borrow().as_ref().unwrap());

                    let info_dialog = adw::AlertDialog::builder()
                        .heading(&gettext("Invalid Port"))
                        .body(
                            &formatx!(
                                gettext(
                                    "The chosen static port \"{}\" is not available. Try a different port above 1024."
                                ),
                                port_number
                            )
                            .unwrap_or_default(),
                        )
                        .default_response("ok")
                        .build();
                    info_dialog.add_response("ok", &gettext("_Ok"));
                    info_dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
                    info_dialog.present(
                        imp.obj()
                            .root()
                            .and_downcast_ref::<Window>(),
                    );
                };
            }
        ));
        let _changed_signal_handle = imp.static_port_entry.connect_changed(clone!(
            #[strong]
            changed_signal_handle,
            #[strong]
            prev_validation_state,
            move |obj| {
                let parsed_port_number = obj.text().as_str().parse::<u16>();
                set_entry_validation_state(
                    &obj,
                    parsed_port_number.is_ok() && parsed_port_number.unwrap() > 1024,
                    &prev_validation_state,
                    changed_signal_handle.borrow().as_ref().unwrap(),
                );
            }
        ));
        *changed_signal_handle.as_ref().borrow_mut() = Some(_changed_signal_handle);

        // Check if we still have access to the set "Downloads Folder"
        {
            let download_folder = imp.settings.string("download-folder");
            let download_folder_exists = std::fs::exists(&download_folder).unwrap_or_default();

            if !download_folder_exists {
                let fallback = xdg_download_with_fallback();

                tracing::warn!(
                    ?download_folder,
                    ?fallback,
                    "Couldn't access Downloads folder. Resetting to fallback"
                );

                // Fallback for when user doesn't select a download folder when prompted
                imp.settings
                    .set_string("download-folder", fallback.to_str().unwrap())
                    .unwrap();

                add_toast(
                    imp.obj().upcast_ref(),
                    adw::Toast::builder()
                        .title(&gettext("Can't access Downloads folder"))
                        .button_label(&gettext("Pick Folder"))
                        .action_name("win.pick-download-folder")
                        .build(),
                );
            }
        }

        imp.download_folder_row.set_subtitle(
            &strip_user_home_prefix(&imp.settings.string("download-folder")).to_string_lossy(),
        );
        imp.download_folder_pick_button.connect_clicked(clone!(
            #[weak]
            imp,
            move |_| {
                imp.obj().pick_download_folder();
            }
        ));
    }

    async fn portal_request_background(&self, auto_start: Option<bool>) -> Option<Background> {
        let imp = self.imp();

        let mut request = Background::request()
            .identifier(ashpd::WindowIdentifier::from_native(&self.native().unwrap()).await)
            .reason(gettext("Packet wants to run in the background").as_str());

        if let Some(autostart) = auto_start {
            request = request.auto_start(autostart);
            if autostart {
                request = request
                    .command(["packet", "--background"])
                    .dbus_activatable(false);
            }
        }

        let response = request.send().await.and_then(|it| it.response());

        match response {
            Ok(response) => {
                self.imp()
                    .is_background_allowed
                    .replace(response.run_in_background());

                if !response.run_in_background() {
                    let _g = SignalBlockGuard::new(
                        &*imp.run_in_background_switch,
                        &imp.run_in_background_switch_handler_id,
                    );
                    _ = imp.settings.set_boolean("run-in-background", false);
                }
                if auto_start.is_some_and(|req| req && !response.auto_start()) {
                    let _g = SignalBlockGuard::new(
                        &*imp.auto_start_switch,
                        &imp.auto_start_switch_handler_id,
                    );
                    _ = imp.settings.set_boolean("auto-start", false);
                }

                Some(response)
            }
            Err(err) => {
                tracing::warn!("Background request denied: {:#}", err);

                imp.is_background_allowed.replace(false);

                {
                    let _g1 = SignalBlockGuard::new(
                        &*imp.run_in_background_switch,
                        &imp.run_in_background_switch_handler_id,
                    );
                    let _g2 = SignalBlockGuard::new(
                        &*imp.auto_start_switch,
                        &imp.auto_start_switch_handler_id,
                    );

                    _ = imp.settings.set_boolean("auto-start", false);
                    _ = imp.settings.set_boolean("run-in-background", false);
                }

                None
            }
        }
    }

    fn request_background_at_start(&self) {
        // "Run in Background" is gone (Hide to Panel replaces it on COSMIC).
        if true {
            return;
        }

        glib::spawn_future_local(clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                if let Some(response) = this.portal_request_background(None).await
                    && response.run_in_background()
                {
                    tracing::debug!(?response, "Background request successful");
                } else {
                    add_toast(
                        this.upcast_ref(),
                        adw::Toast::new(&gettext("Packet cannot run in the background")),
                    );
                }
            }
        ));
    }

    fn pick_download_folder(&self) {
        let imp = self.imp();

        glib::spawn_future_local(clone!(
            #[weak]
            imp,
            async move {
                if let Ok(file) = gtk::FileDialog::new()
                    .select_folder_future(imp.obj().root().and_downcast_ref::<Window>())
                    .await
                {
                    // TODO: Maybe format the display path in the preferences?
                    // `Sandbox: Music` or `Music` instead of `/run/user/1000/_/Music` (for mounted paths)
                    // This would require storing the display string in gschema however
                    //
                    // Check whether it's a sandbox path or not by matching the path
                    // against the xattr host path, if it doesn't match, it's sandbox
                    //
                    // Flatpak metadata is available from `/.flatpak-info`, which contains info
                    // about host filesystem paths being available to the app, and much more.

                    // Path provided is host path if the app has been granted host access to it via
                    // --filesystem. Otherwise, it's a mounted path.
                    //
                    // Now, there's an issue with the vscode-flatpak extension where while running
                    // the app through it, the path given by FileChooser is always a mounted path.
                    // Leaving this note here so as to not base our logic on this wrong behaviour.
                    let folder_path = file.path().unwrap();

                    let display_path = strip_user_home_prefix(&folder_path);

                    tracing::debug!(
                        ?folder_path,
                        ?display_path,
                        "Selected custom downloads folder"
                    );

                    imp.download_folder_row
                        .set_subtitle(&display_path.to_string_lossy());

                    imp.settings
                        .set_string("download-folder", folder_path.to_str().unwrap())
                        .unwrap();
                    imp.rqs
                        .lock()
                        .await
                        .as_mut()
                        .unwrap()
                        .set_download_path(Some(folder_path));
                };
            }
        ));
    }

    #[cfg(target_os = "linux")]
    /// There's `tray-icon` for cross-platform systray support but on linux it still relies on gtk3 which doesn't
    /// work with gtk4 environment.
    ///
    /// https://github.com/tauri-apps/tray-icon/pull/201
    fn setup_tray_icon(&self) {
        let imp = self.imp();

        imp.tray_icon_group.set_visible(true);

        let is_enable_tray_icon = imp.settings.boolean("enable-tray-icon");
        tracing::debug!(?is_enable_tray_icon);
        if is_enable_tray_icon {
            self.enable_tray_icon();
        }
    }

    #[cfg(target_os = "linux")]
    async fn disable_tray_icon(&self) {
        let imp = self.imp();

        if let Some(ref mut handle) = *imp.tray_icon_handle.borrow_mut() {
            tracing::debug!("Disabling tray icon");
            handle.shutdown().await;
        }
        imp.tray_icon_handle.take();
    }

    #[cfg(target_os = "linux")]
    fn enable_tray_icon(&self) -> glib::JoinHandle<()> {
        use crate::tray;
        use ksni::*;

        let imp = self.imp();

        tracing::debug!("Enabling tray icon");
        let (tx, mut rx) = tokio::sync::mpsc::channel::<tray::TrayMessage>(1);
        let handle = glib::spawn_future_local(clone!(
            #[weak]
            imp,
            async move {
                let devices = imp.obj().tray_devices();
                let tray = crate::tray::Tray { tx: tx, devices };
                let handle = tray
                    .disable_dbus_name(ashpd::is_sandboxed())
                    // Fixes missing tray icon when the app is launched early via autostart on some desktop
                    // environments.
                    // See https://github.com/nozwock/packet/issues/152
                    .assume_sni_available(true)
                    .spawn()
                    .await
                    .inspect_err(
                        |err| tracing::warn!(%err, "Failed to setup KStatusNotifierItem tray icon"),
                    )
                    .ok();
                *imp.tray_icon_handle.borrow_mut() = handle;
            }
        ));

        glib::spawn_future_local(clone!(
            #[weak]
            imp,
            async move {
                while let Some(msg) = rx.recv().await {
                    match msg {
                        tray::TrayMessage::OpenWindow => {
                            imp.obj().present();
                        }
                        tray::TrayMessage::QuickSend => {
                            imp.obj().present_quick_send();
                        }
                        tray::TrayMessage::SendFiles(id) => {
                            imp.obj().send_files_to(id, None);
                        }
                        tray::TrayMessage::SendText(id) => {
                            imp.obj().send_text_to(id);
                        }
                        tray::TrayMessage::Quit => {
                            imp.should_quit.replace(true);
                            // FIXME: If preference window is opened, that window gets closed instead of
                            // Window for some reason
                            imp.obj().close();
                        }
                    }
                }
            }
        ));

        handle
    }

    fn setup_ui(&self) {
        self.setup_bottom_bar();

        self.setup_status_pages();
        self.setup_main_page();
        self.setup_manage_files_page();
        self.setup_recipient_page();
        self.setup_share_text_page();
    }

    fn present_plugin_success_dialog(&self) {
        let dialog = adw::AlertDialog::builder()
            .heading(&gettext("Plugin Installed"))
            .default_response("done")
            .build();

        dialog.add_response("done", &gettext("Done"));
        dialog.set_response_appearance("done", adw::ResponseAppearance::Suggested);

        let info_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .halign(gtk::Align::Center)
            .spacing(8)
            .build();
        dialog.set_extra_child(Some(&info_box));

        let pkg_info_label = gtk::Label::builder()
            .use_markup(true)
            .wrap(true)
            .label(
                &formatx!(
                    gettext(
                        "The plugin was installed successfully, but requires the \
                        following packages to function: {}"
                    ),
                    "<tt>nautilus-python, python-dbus</tt>",
                )
                .unwrap_or_default(),
            )
            .build();
        info_box.append(&pkg_info_label);

        let pkg_info_link_label = gtk::Label::builder()
            .use_markup(true)
            .wrap(true)
            .label(
                &formatx!(
                    gettext(
                        "Package names may vary by distribution, visit <a {}>this \
                        link</a> for details."
                    ),
                    // Keeping it out of the msgid so that translators are less
                    // likely to mess something in here
                    "href=\"https://github.com/nozwock/packet?tab=readme-ov-file#plugin-requirements\""
                )
                .unwrap_or_default(),
            )
            .build();
        info_box.append(&pkg_info_link_label);

        let restart_info_label = gtk::Label::builder()
            .wrap(true)
            .label(&gettext(
                "Once that's done, restart Nautilus (e.g., by logging out and back in) to load the plugin.",
            ))
            .build();
        info_box.append(&restart_info_label);

        dialog.present(self.root().as_ref());
    }

    fn present_plugin_error_dialog(&self, extensions_display_dir: &str) {
        let dialog = adw::AlertDialog::builder()
            .heading(&gettext("Installation Failed"))
            .default_response("close")
            .build();

        dialog.add_response("close", &gettext("Close"));
        dialog.set_response_appearance("close", adw::ResponseAppearance::Suggested);

        let info_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .halign(gtk::Align::Center)
            .spacing(8)
            .build();
        dialog.set_extra_child(Some(&info_box));

        let info_label = gtk::Label::builder()
            .use_markup(true)
            .wrap(true)
            .label(&gettext(
                "Plugin installation failed. Make sure the following directory \
                exists and is accessible by Packet:",
            ))
            .build();
        info_box.append(&info_label);

        let extensions_dir_label = gtk::Label::builder()
            .selectable(true)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .label(extensions_display_dir)
            .css_classes(["command_snippet"])
            .build();
        info_box.append(&extensions_dir_label);

        dialog.present(self.root().as_ref());
    }

    pub async fn spawn_send_files_receiver(&self, rx: async_channel::Receiver<Vec<String>>) {
        let imp = self.imp();

        while let Ok(files) = rx.recv().await {
            // Bring the app window to focus
            self.present();

            imp.manage_files_model.remove_all();
            let success = self.handle_added_files_to_send(
                &imp.manage_files_model,
                files
                    .into_iter()
                    .map(|it| gio::File::for_path(it))
                    .collect::<Vec<_>>(),
            );
            if success {
                self.present_recipients_dialog();
            } else {
                self.close_recipients_dialog();
            }
        }
    }

    fn present_recipients_dialog(&self) {
        self.present_recipients_dialog_for(None);
    }

    /// Opens the recipients list with the devices already found, and starts
    /// sending to `target` (a device tapped on the main page) right away.
    fn present_recipients_dialog_for(&self, target: Option<String>) {
        let imp = self.imp();

        if imp.is_recipients_dialog_opened.get() {
            return;
        }

        // Clear previous recipients
        imp.send_transfers_id_cache.blocking_lock().clear();
        imp.recipient_model.remove_all();

        // Devices already found don't get announced again while discovery
        // keeps running: list them now. Cards pick up the files to send as
        // they're created.
        {
            let mut cache = imp.send_transfers_id_cache.blocking_lock();
            for info in imp.nearby.borrow().iter().rev() {
                let obj = SendRequestState::new();
                obj.set_endpoint_info(info.clone());
                imp.recipient_model.insert(0, &obj);
                cache.insert(info.id.clone(), obj);
            }
        }

        imp.obj().start_mdns_discovery(None);

        imp.select_recipients_dialog.present(self.root().as_ref());
        imp.is_recipients_dialog_opened.set(true);

        if let Some(id) = target {
            let item = imp
                .send_transfers_id_cache
                .blocking_lock()
                .get(&id)
                .cloned();
            if let Some(item) = item {
                widgets::send_to(self, &item);
            }
        }
    }

    /// A device found nearby: add, update or drop its tile.
    fn update_nearby(&self, info: objects::EndpointInfo) {
        let imp = self.imp();
        {
            let mut nearby = imp.nearby.borrow_mut();
            nearby.retain(|it| it.id != info.id);
            // No `present` is how a device that left is announced.
            if info.present.is_some() {
                nearby.insert(0, info);
            }
        }
        self.rebuild_nearby_tiles();
    }

    fn rebuild_nearby_tiles(&self) {
        self.update_tray_devices();
        self.rebuild_quick_send_list();

        let imp = self.imp();
        let flowbox = imp.nearby_flowbox.get();
        flowbox.remove_all();

        let nearby = imp.nearby.borrow();
        imp.nearby_section.set_visible(!nearby.is_empty());
        for info in nearby.iter() {
            let name = info
                .name
                .clone()
                .unwrap_or_else(|| gettext("Unknown device").into());

            let tile = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(8)
                .build();
            tile.append(
                &adw::Avatar::builder()
                    .size(40)
                    .show_initials(true)
                    .text(&name)
                    .halign(gtk::Align::Start)
                    .build(),
            );
            tile.append(
                &gtk::Label::builder()
                    .label(&name)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["heading"])
                    .build(),
            );
            tile.append(
                &gtk::Label::builder()
                    .label(&gettext("Tap to send"))
                    .xalign(0.0)
                    .css_classes(["caption", "dimmed"])
                    .build(),
            );

            let button = gtk::Button::builder()
                .child(&tile)
                .css_classes(["nearby-tile"])
                .tooltip_text(&formatx!(gettext("Send to {}"), name).unwrap_or_default())
                .build();
            let id = info.id.clone();
            button.connect_clicked(clone!(
                #[weak(rename_to = this)]
                self,
                move |_| {
                    this.send_to_nearby(id.clone());
                }
            ));
            flowbox.append(&button);
        }
    }

    /// A nearby tile was tapped: send what's chosen, or ask for files first.
    fn send_to_nearby(&self, id: String) {
        let imp = self.imp();
        let on_files_page = imp
            .main_nav_view
            .visible_page_tag()
            .is_some_and(|t| t == "manage_files_nav_page");
        if on_files_page && imp.manage_files_model.n_items() > 0 {
            self.present_recipients_dialog_for(Some(id));
        } else {
            self.send_files_to(id, None);
        }
    }

    /// Asks for files, then sends them to `id`. `parent` is the window the
    /// file chooser belongs to (the main window when None).
    fn send_files_to(&self, id: String, parent: Option<gtk::Window>) {
        let imp = self.imp();
        imp.manage_files_model.remove_all();
        *imp.pending_target.borrow_mut() = Some(id);
        self.add_files_via_dialog_on(parent);
    }

    /// Opens the text page; Send To then goes straight to `id`.
    fn send_text_to(&self, id: String) {
        let imp = self.imp();
        self.present();
        *imp.pending_target.borrow_mut() = Some(id);
        if imp
            .main_nav_view
            .visible_page_tag()
            .is_none_or(|t| t != "share_text_nav_page")
        {
            imp.main_nav_view.pop_to_tag("main_nav_page");
            imp.main_nav_view.push_by_tag("share_text_nav_page");
        }
        imp.share_text_view.grab_focus();
    }

    fn tray_devices(&self) -> Vec<(String, String)> {
        self.imp()
            .nearby
            .borrow()
            .iter()
            .map(|it| {
                (
                    it.id.clone(),
                    it.name.clone().unwrap_or_else(|| gettext("Unknown device")),
                )
            })
            .collect()
    }

    fn update_tray_devices(&self) {
        let devices = self.tray_devices();
        glib::spawn_future_local(async move {
            if crate::dbus::get_connection().await.is_none() {
                return;
            }
            let iface_ref = crate::dbus::packet_iface().await;
            let mut iface = iface_ref.get_mut().await;
            if iface.nearby != devices {
                iface.nearby = devices;
                _ = iface.nearby_changed(iface_ref.signal_emitter()).await;
            }
        });

        #[cfg(target_os = "linux")]
        {
            let handle = self.imp().tray_icon_handle.borrow().clone();
            if let Some(handle) = handle {
                let devices = self.tray_devices();
                glib::spawn_future_local(async move {
                    handle.update(move |tray| tray.devices = devices).await;
                });
            }
        }
    }

    /// The small window from the tray icon: nearby devices, each with Files
    /// and Text, and a drop target for files.
    fn present_quick_send(&self) {
        let imp = self.imp();
        if let Some(win) = imp.quick_send_window.borrow().as_ref() {
            win.present();
            return;
        }

        let win = adw::Window::builder()
            .title(&gettext("Quick Send"))
            .default_width(340)
            .default_height(420)
            .build();
        win.set_application(self.application().as_ref());

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(6)
            .margin_bottom(18)
            .margin_start(18)
            .margin_end(18)
            .build();

        let drop_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .css_classes(["drop-zone", "quick-drop"])
            .build();
        drop_box.append(
            &gtk::Image::builder()
                .icon_name("packet-send-symbolic")
                .pixel_size(28)
                .css_classes(["dimmed"])
                .build(),
        );
        let status = gtk::Label::builder()
            .label(&gettext("Drop files here, or pick a device"))
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes(["heading"])
            .build();
        drop_box.append(&status);
        content.append(&drop_box);

        content.append(
            &gtk::Label::builder()
                .label(&gettext("Nearby"))
                .xalign(0.0)
                .css_classes(["heading", "dimmed"])
                .build(),
        );
        let list = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build();
        content.append(&scroller);

        let open_button = gtk::Button::builder()
            .label(&gettext("Open Packet"))
            .css_classes(["flat"])
            .build();
        open_button.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            #[weak]
            win,
            move |_| {
                win.close();
                this.present();
            }
        ));
        content.append(&open_button);

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&content));
        win.set_content(Some(&toolbar));

        // Files dropped anywhere on the window wait for a device to be picked.
        let drop = gtk::DropTarget::builder()
            .actions(gdk::DragAction::COPY)
            .formats(&gdk::ContentFormats::for_type(gdk::FileList::static_type()))
            .build();
        drop.connect_drop(clone!(
            #[weak(rename_to = this)]
            self,
            #[upgrade_or]
            false,
            move |_, value, _, _| {
                let imp = this.imp();
                if let Ok(file_list) = value.get::<gdk::FileList>() {
                    imp.manage_files_model.remove_all();
                    if this.handle_added_files_to_send(&imp.manage_files_model, file_list.files()) {
                        this.rebuild_quick_send_list();
                    }
                }
                true
            }
        ));
        win.add_controller(drop);

        win.connect_close_request(clone!(
            #[weak(rename_to = this)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_| {
                let imp = this.imp();
                imp.quick_send_window.take();
                imp.quick_send_list.take();
                imp.quick_send_status.take();
                if !this.is_visible() && !imp.is_recipients_dialog_opened.get() {
                    this.stop_mdns_discovery();
                }
                glib::Propagation::Proceed
            }
        ));

        *imp.quick_send_window.borrow_mut() = Some(win.clone());
        *imp.quick_send_list.borrow_mut() = Some(list);
        *imp.quick_send_status.borrow_mut() = Some(status);
        // Files from an earlier visit don't carry over.
        if !self.is_visible() {
            imp.manage_files_model.remove_all();
        }
        self.rebuild_quick_send_list();

        // Look for devices while it's open.
        if imp
            .root_stack
            .visible_child_name()
            .is_some_and(|n| n == "main_page")
        {
            self.start_mdns_discovery(None);
        }
        win.present();
    }

    fn rebuild_quick_send_list(&self) {
        let imp = self.imp();
        let Some(list) = imp.quick_send_list.borrow().clone() else {
            return;
        };
        let staged = imp.manage_files_model.n_items();
        if let Some(status) = imp.quick_send_status.borrow().as_ref() {
            status.set_label(&if staged > 0 {
                formatx!(
                    ngettext(
                        "{} file ready. Pick a device",
                        "{} files ready. Pick a device",
                        staged
                    ),
                    staged
                )
                .unwrap_or_default()
            } else {
                gettext("Drop files here, or pick a device")
            });
        }

        while let Some(child) = list.first_child() {
            list.remove(&child);
        }

        let nearby = imp.nearby.borrow().clone();
        if nearby.is_empty() {
            list.append(
                &gtk::Label::builder()
                    .label(&gettext(
                        "Looking for devices… Unlock the phone and set Quick Share to Everyone. No pairing needed.",
                    ))
                    .wrap(true)
                    .xalign(0.0)
                    .css_classes(["dimmed"])
                    .build(),
            );
            return;
        }

        for info in nearby {
            let name = info
                .name
                .clone()
                .unwrap_or_else(|| gettext("Unknown device"));
            let row = gtk::Box::builder()
                .spacing(10)
                .css_classes(["nearby-tile"])
                .build();
            row.append(
                &adw::Avatar::builder()
                    .size(32)
                    .show_initials(true)
                    .text(&name)
                    .build(),
            );
            row.append(
                &gtk::Label::builder()
                    .label(&name)
                    .hexpand(true)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["heading"])
                    .build(),
            );

            // Weak: the window owns this button.
            let quick_win = imp
                .quick_send_window
                .borrow()
                .as_ref()
                .map(|w| w.upcast_ref::<gtk::Window>().downgrade());
            if staged > 0 {
                let send = gtk::Button::builder()
                    .label(&gettext("Send"))
                    .valign(gtk::Align::Center)
                    .css_classes(["suggested-action"])
                    .build();
                let id = info.id.clone();
                send.connect_clicked(clone!(
                    #[weak(rename_to = this)]
                    self,
                    move |_| {
                        this.close_quick_send();
                        this.present();
                        this.present_recipients_dialog_for(Some(id.clone()));
                    }
                ));
                row.append(&send);
            } else {
                let files = gtk::Button::builder()
                    .label(&gettext("Files"))
                    .valign(gtk::Align::Center)
                    .css_classes(["suggested-action"])
                    .build();
                let id = info.id.clone();
                files.connect_clicked(clone!(
                    #[weak(rename_to = this)]
                    self,
                    move |_| {
                        let parent = quick_win.as_ref().and_then(|w| w.upgrade());
                        this.send_files_to(id.clone(), parent);
                    }
                ));
                row.append(&files);

                let text = gtk::Button::builder()
                    .label(&gettext("Text"))
                    .valign(gtk::Align::Center)
                    .build();
                let id = info.id.clone();
                text.connect_clicked(clone!(
                    #[weak(rename_to = this)]
                    self,
                    move |_| {
                        this.close_quick_send();
                        this.send_text_to(id.clone());
                    }
                ));
                row.append(&text);
            }
            list.append(&row);
        }
    }

    /// A send changed: keep what the applet shows in step.
    fn update_api_transfer(&self, id: &str, msg: &rqs_lib::channel::MessageClient) {
        use rqs_lib::TransferState as S;
        let Some(state) = msg.state.clone() else {
            return;
        };
        let (acked, total) = msg
            .metadata
            .as_ref()
            .map_or((0, 0), |m| (m.ack_bytes, m.total_bytes));
        let link = msg.metadata.as_ref().and_then(|m| m.link);
        let code = msg
            .metadata
            .as_ref()
            .and_then(|m| m.pin_code.clone())
            .unwrap_or_default();
        let (text, finished) = match state {
            S::Initial | S::SentUkeyClientInit | S::SentUkeyClientFinish => (
                if code.is_empty() {
                    connecting_text()
                } else {
                    formatx!(gettext("Accept on the other device · code {}"), &code)
                        .unwrap_or_default()
                },
                false,
            ),
            S::SentPairedKeyEncryption | S::SentPairedKeyResult | S::SentIntroduction => (
                formatx!(gettext("Accept on the other device · code {}"), &code)
                    .unwrap_or_default(),
                false,
            ),
            S::SendingFiles => (
                match link {
                    Some(rqs_lib::TransferLink::PreparingWifi) => {
                        gettext("Setting up a direct Wi-Fi connection…")
                    }
                    Some(rqs_lib::TransferLink::SwitchingToWifi) => {
                        gettext("Connecting to the phone’s Wi-Fi…")
                    }
                    Some(rqs_lib::TransferLink::WaitingForPhone) => {
                        gettext("Waiting for the phone to join the direct Wi-Fi…")
                    }
                    Some(rqs_lib::TransferLink::Bluetooth)
                    | Some(rqs_lib::TransferLink::WifiFailed) => {
                        gettext("Sending over Bluetooth (slow)…")
                    }
                    Some(rqs_lib::TransferLink::DirectWifi { mhz }) if mhz > 0 => {
                        formatx!(gettext("Sending over direct Wi-Fi, {}…"), wifi_band(mhz))
                            .unwrap_or_default()
                    }
                    _ => gettext("Sending over direct Wi-Fi…"),
                },
                false,
            ),
            S::Finished => (gettext("Sent"), true),
            S::Rejected => (gettext("Declined"), true),
            S::Cancelled => (gettext("Canceled"), true),
            S::Disconnected => (gettext("Didn’t go through"), true),
            _ => return,
        };
        let imp = self.imp();
        let still_connecting = matches!(
            state,
            S::Initial | S::SentUkeyClientInit | S::SentUkeyClientFinish
        ) && code.is_empty();
        // Failed before any file moved, and not declined: the phone dropped
        // the connection while setting up (it happens), so one more go.
        let never_reached = matches!(state, S::Disconnected)
            && (imp.api_connecting.borrow().contains(id) || imp.api_unsent.borrow().contains(id));
        if matches!(state, S::SendingFiles) || finished {
            imp.api_unsent.borrow_mut().remove(id);
        }
        if still_connecting {
            imp.api_connecting.borrow_mut().insert(id.to_string());
            self.start_connecting_timer();
        } else {
            imp.api_connecting.borrow_mut().remove(id);
        }
        let mut text = text;
        if never_reached {
            // One more go on its own: the phone often answers the second time
            // (a new Bluetooth address, the screen woke up).
            let retry = imp
                .quiet_sends
                .borrow_mut()
                .get_mut(id)
                .filter(|(_, retried)| !retried)
                .map(|(send, retried)| {
                    *retried = true;
                    send.clone()
                });
            if let Some(send) = retry {
                tracing::info!(
                    id,
                    "The phone dropped the connection, trying again once it's back"
                );
                imp.api_unsent.borrow_mut().insert(id.to_string());
                self.set_api_transfer(
                    id,
                    gettext("The phone dropped the connection, trying again…"),
                    0.0,
                    false,
                );
                self.retry_when_back(id, send);
                return;
            }
            imp.api_unsent.borrow_mut().remove(id);
            text = gettext("Couldn’t reach the phone · unlock it, keep it close and try again");
        }
        if finished {
            imp.quiet_sends.borrow_mut().remove(id);
        }
        let progress = if total > 0 {
            acked as f64 / total as f64
        } else {
            0.0
        };
        self.set_api_transfer(id, text, progress, finished);
    }

    /// Retrying right away fails: the phone is still busy with the dropped
    /// connection, and usually shows up under a new Bluetooth address a few
    /// seconds later. So: retry once it's seen again, not before 8 seconds
    /// after the drop, and after 20 seconds at the latest.
    fn retry_when_back(&self, id: &str, send: rqs_lib::SendInfo) {
        let imp = self.imp();
        imp.retry_wait
            .borrow_mut()
            .insert(id.to_string(), (send, std::time::Instant::now()));
        self.start_mdns_discovery(None);
        self.stop_search_later();
        let (this, id) = (self.clone(), id.to_string());
        glib::timeout_add_seconds_local_once(20, move || this.retry_now(&id));
    }

    /// The phone answered the search again: retry a waiting send.
    fn phone_seen_again(&self, id: &str) {
        let Some(dropped) = self.imp().retry_wait.borrow().get(id).map(|(_, t)| *t) else {
            return;
        };
        let wait = std::time::Duration::from_secs(8).saturating_sub(dropped.elapsed());
        let (this, id) = (self.clone(), id.to_string());
        glib::timeout_add_local_once(wait, move || this.retry_now(&id));
    }

    fn retry_now(&self, id: &str) {
        let imp = self.imp();
        let Some((send, _)) = imp.retry_wait.borrow_mut().remove(id) else {
            return;
        };
        tracing::info!(id, "Trying the send again");
        imp.api_connecting.borrow_mut().insert(id.to_string());
        self.start_connecting_timer();
        self.queue_send(send);
    }

    fn set_api_transfer(&self, id: &str, text: String, progress: f64, finished: bool) {
        let imp = self.imp();
        {
            let mut list = imp.api_transfers.borrow_mut();
            list.retain(|(i, ..)| i != id);
            list.insert(0, (id.to_string(), text, progress, finished));
            list.truncate(4);
        }
        self.publish_api_transfers();
    }

    /// Counts the seconds on sends still reaching the phone, so they never
    /// look frozen.
    fn start_connecting_timer(&self) {
        let imp = self.imp();
        if imp.api_connecting_timer.replace(true) {
            return;
        }
        glib::timeout_add_seconds_local(
            1,
            clone!(
                #[weak(rename_to = this)]
                self,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    let imp = this.imp();
                    let ids = imp.api_connecting.borrow().clone();
                    if ids.is_empty() {
                        imp.api_connecting_timer.set(false);
                        return glib::ControlFlow::Break;
                    }
                    let text = connecting_text();
                    for (i, t, ..) in imp.api_transfers.borrow_mut().iter_mut() {
                        if ids.contains(i) {
                            *t = text.clone();
                        }
                    }
                    this.publish_api_transfers();
                    glib::ControlFlow::Continue
                }
            ),
        );
    }

    /// Tells the panel applet whether direct Wi-Fi needs its setup.
    fn publish_setup_status(&self) {
        let imp = self.imp();
        let status = (imp.setup_needed.get(), imp.setup_running.get());
        glib::spawn_future_local(async move {
            if crate::dbus::get_connection().await.is_none() {
                return;
            }
            let iface_ref = crate::dbus::packet_iface().await;
            let mut iface = iface_ref.get_mut().await;
            (iface.setup_needed, iface.setup_running) = status;
        });
    }

    /// The one-time direct Wi-Fi setup without the window (from the panel
    /// or a notification): the system asks for the password, a notification
    /// tells how it went.
    fn run_setup_quietly(&self) {
        let imp = self.imp();
        if imp.setup_running.replace(true) {
            return;
        }
        self.publish_setup_status();
        glib::spawn_future_local(clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                let (title, body) = match crate::hotspot_setup::run().await {
                    Ok(()) => {
                        tracing::info!("Hotspot helper installed");
                        (
                            gettext("Fast transfers are ready"),
                            gettext("Files now come over direct Wi-Fi."),
                        )
                    }
                    Err(err) => {
                        tracing::error!(%err, "Hotspot helper setup failed");
                        (
                            gettext("Setup didn’t finish"),
                            gettext("You can try again from the panel or in Preferences."),
                        )
                    }
                };
                crate::utils::spawn_notification(
                    "direct-wifi-setup".into(),
                    ashpd::desktop::notification::Notification::new(&title).body(body.as_str()),
                );
                this.imp().setup_running.set(false);
                this.update_fast_transfer_setup_row();
            }
        ));
    }

    /// A transfer fell back to Bluetooth: if that's because direct Wi-Fi
    /// was never set up (or the helper is outdated), say so once.
    fn notify_setup_needed(&self) {
        let imp = self.imp();
        if !imp.setup_needed.get() || imp.setup_notified.replace(true) {
            return;
        }
        crate::utils::spawn_notification(
            "direct-wifi-setup".into(),
            ashpd::desktop::notification::Notification::new(&gettext("Transfers are slow"))
                .body(
                    gettext("Direct Wi-Fi needs a one-time setup, so files come over Bluetooth.")
                        .as_str(),
                )
                .default_action("setup-direct-wifi")
                .button(ashpd::desktop::notification::Button::new(
                    &gettext("Set Up"),
                    "setup-direct-wifi",
                )),
        );
    }

    fn publish_api_transfers(&self) {
        let imp = self.imp();
        let transfers = imp.api_transfers.borrow().clone();
        glib::spawn_future_local(async move {
            if crate::dbus::get_connection().await.is_none() {
                return;
            }
            let iface_ref = crate::dbus::packet_iface().await;
            let mut iface = iface_ref.get_mut().await;
            iface.transfers = transfers;
            _ = iface.transfers_changed(iface_ref.signal_emitter()).await;
        });
    }

    /// An incoming request changed: keep the applet's card in step.
    fn update_api_incoming(&self, id: &str, msg: &rqs_lib::channel::MessageClient) {
        use rqs_lib::TransferState as S;
        use rqs_lib::hdl::info::{TransferPayload, TransferPayloadKind};
        let Some(state) = msg.state.clone() else {
            return;
        };
        // What the connection is doing, as the app's progress dialog says it.
        let link = match msg.metadata.as_ref().and_then(|m| m.link) {
            Some(rqs_lib::TransferLink::PreparingWifi) => {
                gettext("Setting up a direct Wi-Fi connection…")
            }
            Some(rqs_lib::TransferLink::WaitingForPhone) => {
                gettext("Waiting for the phone to join the direct Wi-Fi…")
            }
            Some(rqs_lib::TransferLink::SwitchingToWifi) => {
                gettext("Phone joined, switching from Bluetooth to Wi-Fi…")
            }
            Some(rqs_lib::TransferLink::DirectWifi { mhz }) => {
                formatx!(gettext("Direct Wi-Fi, {}"), wifi_band(mhz)).unwrap_or_default()
            }
            Some(rqs_lib::TransferLink::Bluetooth | rqs_lib::TransferLink::WifiFailed)
                if self.imp().setup_needed.get() =>
            {
                self.notify_setup_needed();
                gettext("Direct Wi-Fi needs setup, using Bluetooth (slow)")
            }
            Some(rqs_lib::TransferLink::Bluetooth) => gettext("Over Bluetooth, this is slow"),
            Some(rqs_lib::TransferLink::WifiFailed) => {
                gettext("Direct Wi-Fi didn’t work, using Bluetooth (slow)")
            }
            None => String::new(),
        };
        let status = match state {
            S::WaitingForUserConsent => "waiting".to_string(),
            // "receiving|<what the connection is doing>"
            S::ReceivingFiles => format!("receiving|{link}"),
            S::Finished => "done".to_string(),
            S::Rejected | S::Cancelled | S::Disconnected => "failed".to_string(),
            S::Initial => return,
            _ => "connecting".to_string(),
        };
        let meta = msg.metadata.as_ref();
        let from = meta
            .and_then(|m| m.source.as_ref())
            .map(|s| s.name.clone())
            .unwrap_or_else(|| gettext("A device"));
        let what = match meta.map(|m| &m.payload_kind) {
            Some(TransferPayloadKind::Text) => gettext("some text"),
            Some(TransferPayloadKind::Url) => gettext("a link"),
            Some(TransferPayloadKind::WiFi) => gettext("Wi-Fi details"),
            _ => {
                let count = match meta.and_then(|m| m.payload.as_ref()) {
                    Some(TransferPayload::Files(f)) => f.len(),
                    _ => 1,
                };
                let mb = meta.map_or(0, |m| m.total_bytes) as f64 / 1_000_000.0;
                let files = formatx!(ngettext("{} file", "{} files", count as u32), count)
                    .unwrap_or_default();
                if mb > 0.0 {
                    format!("{files} ({mb:.1} MB)")
                } else {
                    files
                }
            }
        };
        let code = meta.and_then(|m| m.pin_code.clone()).unwrap_or_default();
        let progress = meta
            .filter(|m| m.total_bytes > 0)
            .map_or(0.0, |m| m.ack_bytes as f64 / m.total_bytes as f64);

        let imp = self.imp();
        // Keep what the request was about once later messages lack it.
        let previous = imp.api_incoming.borrow().clone();
        let (from, what, code) = match previous {
            Some((pid, pfrom, pwhat, pcode, ..)) if pid == id && meta.is_none() => {
                (pfrom, pwhat, pcode)
            }
            _ => (from, what, code),
        };
        imp.api_incoming.replace(Some((
            id.to_string(),
            from,
            what,
            code,
            status.clone(),
            progress,
        )));
        self.publish_api_incoming();

        // A finished request stays on the card for a moment, then goes.
        if status == "done" || status == "failed" {
            let id = id.to_string();
            glib::timeout_add_seconds_local_once(
                8,
                clone!(
                    #[weak(rename_to = this)]
                    self,
                    move || {
                        let imp = this.imp();
                        let same =
                            imp.api_incoming.borrow().as_ref().is_some_and(|it| {
                                it.0 == id && (it.4 == "done" || it.4 == "failed")
                            });

                        if same {
                            imp.api_incoming.replace(None);
                            this.publish_api_incoming();
                        }
                    }
                ),
            );
        }
    }

    fn publish_api_incoming(&self) {
        let incoming: Vec<_> = self.imp().api_incoming.borrow().iter().cloned().collect();
        glib::spawn_future_local(async move {
            if crate::dbus::get_connection().await.is_none() {
                return;
            }
            let iface_ref = crate::dbus::packet_iface().await;
            iface_ref.get_mut().await.incoming = incoming;
        });
    }

    /// Files from "Open With → Packet": on COSMIC with one device nearby they
    /// go straight to it (progress in the panel); otherwise the window opens
    /// with the files, to pick a device.
    pub fn send_opened_files(&self, paths: Vec<String>) {
        let only_device = {
            let nearby = self.imp().nearby.borrow();
            match nearby.as_slice() {
                [one] => Some(one.id.clone()),
                _ => None,
            }
        };
        if on_cosmic()
            && let Some(id) = only_device
        {
            self.send_quietly(&id, rqs_lib::OutboundPayload::Files(paths));
            return;
        }
        let tx = crate::application::send_files_sender(self);
        glib::spawn_future_local(async move {
            if let Some(tx) = tx {
                _ = tx.send(paths).await;
            }
        });
    }

    /// The file picker on its own (no window), then a send to `id`.
    fn pick_and_send_quietly(&self, id: String) {
        // The device as it was when clicked: picking files can take a while,
        // and the list may change meanwhile.
        let info = self
            .imp()
            .nearby
            .borrow()
            .iter()
            .find(|it| it.id == id)
            .cloned();
        gtk::FileDialog::new().open_multiple(
            None::<&gtk::Window>,
            None::<&gio::Cancellable>,
            clone!(
                #[weak(rename_to = this)]
                self,
                move |result| {
                    let Ok(files) = result else {
                        return;
                    };
                    let paths: Vec<String> = files
                        .iter::<gio::File>()
                        .filter_map(|it| it.ok())
                        .filter_map(|f| f.path())
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect();
                    if paths.is_empty() {
                        return;
                    }
                    let payload = rqs_lib::OutboundPayload::Files(paths);
                    let now = this
                        .imp()
                        .nearby
                        .borrow()
                        .iter()
                        .find(|it| it.id == id)
                        .cloned();
                    match now.or(info.clone()) {
                        Some(info) => this.send_quietly_to(info, payload),
                        None => this.send_quietly(&id, payload),
                    }
                }
            ),
        );
    }

    /// Stops looking for devices in a minute, if nobody is looking at them
    /// then (window hidden, dropdown closed).
    fn stop_search_later(&self) {
        let imp = self.imp();
        let generation = imp.search_gen.get() + 1;
        imp.search_gen.set(generation);
        glib::timeout_add_seconds_local_once(
            60,
            clone!(
                #[weak(rename_to = this)]
                self,
                move || {
                    let imp = this.imp();
                    // Something happened since (dropdown opened again, a
                    // send): a later timer decides.
                    if imp.search_gen.get() != generation {
                        return;
                    }
                    // Busy sending or receiving: look again in a minute.
                    if rqs_lib::hdl::sending()
                        || imp.receive_transfer_cache.try_lock().is_ok_and(|it| {
                            it.as_ref().is_some_and(|c| {
                                c.state.event().is_some_and(|e| {
                                    !matches!(
                                        e.msg.as_client_unchecked().state,
                                        None | Some(rqs_lib::TransferState::Finished)
                                            | Some(rqs_lib::TransferState::Cancelled)
                                            | Some(rqs_lib::TransferState::Rejected)
                                            | Some(rqs_lib::TransferState::Disconnected)
                                    )
                                })
                            })
                        })
                    {
                        this.stop_search_later();
                        return;
                    }
                    if !this.is_visible()
                        && !imp.applet_searching.get()
                        && !imp.is_recipients_dialog_opened.get()
                        && imp.quick_send_window.borrow().is_none()
                    {
                        this.stop_mdns_discovery();
                    }
                }
            ),
        );
    }

    /// Sends to a nearby device without any window: the panel applet shows
    /// the progress (the same events feed it).
    fn send_quietly(&self, id: &str, payload: rqs_lib::OutboundPayload) {
        let imp = self.imp();
        let info = imp.nearby.borrow().iter().find(|it| it.id == id).cloned();
        let Some(info) = info else {
            tracing::warn!(id, "Not nearby any more");
            self.set_api_transfer(
                id,
                gettext("The phone isn’t nearby any more · open the menu to look again"),
                0.0,
                true,
            );
            return;
        };
        self.send_quietly_to(info, payload);
    }

    /// From the panel the window may be hidden: then a dialog gets a window
    /// of its own.
    fn present_dialog(&self, dialog: &impl IsA<adw::Dialog>) {
        if self.is_visible() {
            dialog.present(Some(self));
        } else {
            dialog.present(None::<&gtk::Widget>);
        }
    }

    /// Before a send of files: if they're big and the Wi-Fi here is on a
    /// radar channel (the phone is most likely on it, and would take the
    /// files in slowly), offers "Make it faster" first. Small sends, and
    /// sends from other Wi-Fi, just go.
    pub fn before_send(
        &self,
        target: Option<crate::packet_wifi::FasterTarget>,
        then: impl FnOnce() + 'static,
        cancelled: impl FnOnce() + 'static,
    ) {
        let Some(target) = target.filter(|t| !t.files.is_empty()) else {
            then();
            return;
        };
        let total: u64 = target
            .files
            .iter()
            .filter_map(|f| std::fs::metadata(f).ok())
            .map(|m| m.len())
            .sum();
        if total < crate::packet_wifi::BIG_SEND || self.imp().faster.borrow().is_some() {
            then();
            return;
        }
        let this = self.clone();
        glib::spawn_future_local(async move {
            let radar = tokio_runtime()
                .spawn(rqs_lib::hdl::wifi_radar_channel())
                .await
                .ok()
                .flatten();
            if radar.is_none() || !crate::hotspot_setup::is_ready().await {
                then();
                return;
            }
            tracing::info!(
                total,
                "Big send from a radar-channel Wi-Fi, offering Packet's Wi-Fi"
            );
            // Plain words on purpose: no "DFS", no bands, no buffers.
            let dialog = adw::AlertDialog::builder()
                .heading(gettext("Send faster over Packet's Wi-Fi?"))
                .body(gettext(
                    "Files go straight to your phone, never over mobile data or the internet.\n\
                    The Wi-Fi here can slow down big transfers to your phone.",
                ))
                .extra_child(&crate::packet_wifi::why(&crate::packet_wifi::why_text(
                    rqs_lib::SlowCause::PhoneOnRadarWifi,
                )))
                .default_response("faster")
                .close_response("cancel")
                .build();
            dialog.add_responses(&[
                ("cancel", &gettext("Cancel")),
                ("send", &gettext("Send anyway")),
                ("faster", &gettext("Make it faster")),
            ]);
            dialog.set_response_appearance("faster", adw::ResponseAppearance::Suggested);
            let then = RefCell::new(Some(then));
            let cancelled = RefCell::new(Some(cancelled));
            let target = RefCell::new(Some(target));
            dialog.connect_response(
                None,
                clone!(
                    #[weak]
                    this,
                    move |_, response| {
                        if response == "send" {
                            if let Some(f) = then.borrow_mut().take() {
                                f();
                            }
                        } else if response == "faster" {
                            let t = target.borrow_mut().take();
                            let c = cancelled.borrow_mut().take();
                            if let (Some(t), Some(c)) = (t, c) {
                                let on_abort: Box<dyn FnOnce()> = Box::new(c);
                                this.make_faster(Some(t), false, Some(on_abort));
                            }
                        } else if let Some(f) = cancelled.borrow_mut().take() {
                            f();
                        }
                    }
                ),
            );
            this.present_dialog(&dialog);
        });
    }

    /// A send on direct Wi-Fi that runs far below normal speed: the library
    /// works out why and how long it takes (`rqs_lib::SlowSend`, 10 s into the
    /// send), and Packet explains it, once per send, offering "Make it
    /// faster" (Packet's own Wi-Fi). A slow send still goes through.
    fn watch_send_speed(&self, id: &str, msg: &rqs_lib::channel::MessageClient) {
        let imp = self.imp();
        if msg.state != Some(rqs_lib::TransferState::SendingFiles) {
            imp.slow_told.borrow_mut().remove(id);
            // Ended (or stopped for Packet's Wi-Fi): its message goes too.
            let open = imp.slow_dialogs.borrow_mut().remove(id);
            if let Some(dialog) = open {
                let _ = dialog.close();
            }
            return;
        }
        let Some(meta) = msg.metadata.as_ref() else {
            return;
        };
        let Some(slow) = meta.slow else {
            return;
        };
        if imp.faster.borrow().is_some() || !imp.slow_told.borrow_mut().insert(id.to_string()) {
            return;
        }
        tracing::info!(
            id,
            cause = ?slow.cause,
            secs_left = slow.secs_left,
            "Sending slowly, explaining why"
        );
        let target = match &meta.payload {
            Some(rqs_lib::hdl::info::TransferPayload::Files(files)) => {
                Some(crate::packet_wifi::FasterTarget {
                    id: id.to_string(),
                    name: meta
                        .source
                        .as_ref()
                        .map(|s| s.name.clone())
                        .unwrap_or_else(|| gettext("Unknown device")),
                    files: files.clone(),
                })
            }
            _ => None,
        };
        let id = id.to_string();
        let this = self.clone();
        glib::spawn_future_local(async move {
            let can_faster = target.is_some() && crate::hotspot_setup::is_ready().await;
            let imp = this.imp();
            // Ended while checking.
            if !imp.slow_told.borrow().contains(&id) {
                return;
            }
            // Plain words on purpose: first that nothing goes over mobile data.
            let dialog = adw::AlertDialog::builder()
                .heading(
                    formatx!(
                        gettext("Sending slowly · {}"),
                        crate::packet_wifi::about_left(slow.secs_left)
                    )
                    .unwrap_or_default(),
                )
                .body(gettext(
                    "Files go straight to your phone, never over mobile data or the internet.\n\
                    Your phone's current network settings slow down direct transfers.",
                ))
                .extra_child(&crate::packet_wifi::why(&crate::packet_wifi::why_text(
                    slow.cause,
                )))
                .default_response(if can_faster { "faster" } else { "keep" })
                .close_response("keep")
                .build();
            dialog.add_responses(&[("keep", &gettext("Keep going"))]);
            if can_faster {
                dialog.add_responses(&[("faster", &gettext("Make it faster"))]);
                dialog.set_response_appearance("faster", adw::ResponseAppearance::Suggested);
            }
            let target = RefCell::new(target);
            dialog.connect_response(
                None,
                clone!(
                    #[weak]
                    this,
                    #[strong]
                    id,
                    move |_, response| {
                        this.imp().slow_dialogs.borrow_mut().remove(&id);
                        // Still sending? It may have ended meanwhile.
                        let sending = this.imp().slow_told.borrow().contains(&id);
                        if response == "faster" && sending {
                            if let Some(t) = target.borrow_mut().take() {
                                this.make_faster(Some(t), true, None);
                            }
                        }
                    }
                ),
            );
            imp.slow_dialogs
                .borrow_mut()
                .insert(id.clone(), dialog.clone());
            this.present_dialog(&dialog);
        });
    }

    /// Stops a send (as its Cancel button does).
    fn cancel_send(&self, id: &str) {
        let imp = self.imp();
        let mut guard = imp.rqs.blocking_lock();
        if let Some(rqs) = guard.as_mut() {
            _ = rqs
                .message_sender
                .send(rqs_lib::channel::ChannelMessage {
                    id: id.to_string(),
                    msg: rqs_lib::channel::Message::Lib {
                        action: rqs_lib::channel::TransferAction::TransferCancel,
                    },
                })
                .inspect_err(|err| tracing::error!(%err));
        }
    }

    /// "Make it faster": moves a send to Packet's own Wi-Fi. Without a
    /// target, only lets a phone join it once (from Preferences). Stops the
    /// slow send first if `stop_first`. A phone that knows the network and
    /// has no other Wi-Fi joins by itself (in about 5 s), else from the QR
    /// code; the send then starts again over it, and Packet's Wi-Fi stops
    /// when it ends. `on_abort` runs if it ends without that send.
    pub fn make_faster(
        &self,
        target: Option<crate::packet_wifi::FasterTarget>,
        stop_first: bool,
        on_abort: Option<Box<dyn FnOnce()>>,
    ) {
        use crate::packet_wifi::{Faster, Phase};
        let imp = self.imp();
        if imp.faster.borrow().is_some() {
            return;
        }
        let session = imp.faster_session.get() + 1;
        imp.faster_session.set(session);
        tracing::info!(?target, stop_first, "Make it faster");

        let status = gtk::Label::builder()
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build();
        let code_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
        code_box.set_visible(false);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
        content.append(&code_box);
        content.append(&status);
        let sending = target.is_some();
        let dialog = adw::AlertDialog::builder()
            .heading(if sending {
                gettext("Make it faster")
            } else {
                gettext("Faster sending in weak spots")
            })
            .body(if sending {
                gettext(
                    "Your phone joins Packet's Wi-Fi for this transfer, then the send starts \
                    again. Your phone asks you to accept it once more.",
                )
            } else {
                gettext(
                    "Your phone joins Packet's Wi-Fi once. When a send is slow later, it can \
                    switch to it by itself or with this code.",
                )
            })
            .extra_child(&content)
            .close_response("close")
            .build();
        dialog.add_responses(&[("close", &gettext("Cancel"))]);
        let dialog_open = Rc::new(Cell::new(true));
        dialog.connect_closed(clone!(
            #[strong]
            dialog_open,
            move |_| dialog_open.set(false)
        ));
        dialog.connect_response(
            None,
            clone!(
                #[weak(rename_to = this)]
                self,
                move |_, _| {
                    // Closed by the user, not for the send over Packet's Wi-Fi.
                    let ends = this
                        .imp()
                        .faster
                        .borrow()
                        .as_ref()
                        .is_some_and(|f| f.session == session && f.phase != Phase::Sending);
                    if ends {
                        this.faster_end();
                    }
                }
            ),
        );
        imp.faster.replace(Some(Faster {
            session,
            target: target.clone(),
            phase: if stop_first {
                Phase::Stopping
            } else {
                Phase::Starting
            },
            dialog: dialog.clone(),
            dialog_open,
            status: status.clone(),
            code_box,
            on_wifi: false,
            joined: None,
            lan_addr: None,
            on_abort,
        }));
        self.present_dialog(&dialog);

        if stop_first {
            status.set_label(&gettext("Stopping the slow send…"));
            if let Some(t) = &target {
                self.cancel_send(&t.id);
            }
            // Goes on when the send reports it stopped, or after 5 s anyway.
            glib::timeout_add_seconds_local_once(
                5,
                clone!(
                    #[weak(rename_to = this)]
                    self,
                    move || {
                        let stopping =
                            this.imp().faster.borrow().as_ref().is_some_and(|f| {
                                f.session == session && f.phase == Phase::Stopping
                            });
                        if stopping {
                            this.faster_start_wifi();
                        }
                    }
                ),
            );
        } else {
            self.faster_start_wifi();
        }
    }

    fn faster_start_wifi(&self) {
        use crate::packet_wifi::Phase;
        let imp = self.imp();
        let session = {
            let mut faster = imp.faster.borrow_mut();
            let Some(f) = faster.as_mut() else {
                return;
            };
            if !matches!(f.phase, Phase::Stopping | Phase::Starting) {
                return;
            }
            f.phase = Phase::Starting;
            f.status.set_label(&gettext("Starting Packet's Wi-Fi…"));
            f.session
        };
        let (name, password) =
            crate::packet_wifi::credentials(&imp.settings, &self.get_device_name_state());
        let this = self.clone();
        glib::spawn_future_local(async move {
            let (n, p) = (name.clone(), password.clone());
            let started = tokio_runtime()
                .spawn(async move { rqs_lib::hdl::PacketWifi::start(&n, &p).await })
                .await;
            let imp = this.imp();
            let current = imp
                .faster
                .borrow()
                .as_ref()
                .is_some_and(|f| f.session == session && f.phase == Phase::Starting);
            match started {
                Ok(Ok(wifi)) if current => {
                    tracing::info!(gateway = %wifi.gateway(), "Packet's Wi-Fi is up");
                    imp.packet_wifi_ids.borrow_mut().clear();
                    let old = imp.packet_wifi.replace(Some(wifi));
                    if let Some(old) = old {
                        _ = tokio_runtime().spawn_blocking(move || drop(old));
                    }
                    rqs_lib::set_look_on_packet_wifi(true);
                    // Look for the phone on it, and keep looking.
                    imp.search_gen.set(imp.search_gen.get() + 1);
                    this.start_mdns_discovery(Some(true));
                    this.faster_wait_for_phone(session, &name, &password);
                }
                Ok(Ok(wifi)) => {
                    // Closed meanwhile.
                    _ = tokio_runtime().spawn_blocking(move || drop(wifi));
                }
                Ok(Err(err)) => {
                    tracing::error!(err = format!("{err:#}"), "Packet's Wi-Fi couldn't start");
                    this.faster_failed(session);
                }
                Err(err) => {
                    tracing::error!(%err, "Packet's Wi-Fi couldn't start");
                    this.faster_failed(session);
                }
            }
        });
    }

    fn faster_failed(&self, session: u64) {
        use crate::packet_wifi::Phase;
        let mut faster = self.imp().faster.borrow_mut();
        if let Some(f) = faster.as_mut().filter(|f| f.session == session) {
            f.phase = Phase::Failed;
            f.status.set_label(&gettext(
                "Packet's Wi-Fi couldn't start. Try again in a moment.",
            ));
            f.dialog.set_response_label("close", &gettext("Close"));
        }
    }

    /// Packet's Wi-Fi is up: a phone that joined it before gets 6 s to join
    /// by itself (it does within about 5 s when it has no other Wi-Fi),
    /// then the QR code shows. It may still join later.
    fn faster_wait_for_phone(&self, session: u64, name: &str, password: &str) {
        use crate::packet_wifi::Phase;
        let imp = self.imp();
        let known = {
            let mut faster = imp.faster.borrow_mut();
            let Some(f) = faster.as_mut().filter(|f| f.session == session) else {
                return;
            };
            f.phase = Phase::Waiting;
            let code =
                crate::packet_wifi::qr_code(&crate::packet_wifi::qr_text(name, password), 220);
            let hint = gtk::Label::builder()
                .wrap(true)
                .justify(gtk::Justification::Center)
                .build();
            hint.set_markup(&if f.target.is_some() {
                gettext(
                    "Scan with your phone's camera to join Packet's Wi-Fi for this transfer. \
                    It has no internet: if your phone asks, choose <b>Always</b>.",
                )
            } else {
                gettext(
                    "Scan with your phone's camera to join Packet's Wi-Fi. It has no \
                    internet: if your phone asks, choose <b>Always</b>.",
                )
            });
            f.code_box.append(&code);
            f.code_box.append(&hint);
            match &f.target {
                Some(t) if crate::packet_wifi::knows_phone(&imp.settings, &t.name) => {
                    f.status
                        .set_label(&gettext("Connecting your phone to Packet's Wi-Fi…"));
                    true
                }
                _ => {
                    f.code_box.set_visible(true);
                    f.status.set_label(&gettext("Waiting for your phone…"));
                    false
                }
            }
        };
        if known {
            glib::timeout_add_seconds_local_once(
                6,
                clone!(
                    #[weak(rename_to = this)]
                    self,
                    move || {
                        let faster = this.imp().faster.borrow();
                        if let Some(f) = faster.as_ref().filter(|f| {
                            f.session == session && f.phase == Phase::Waiting && !f.on_wifi
                        }) {
                            f.code_box.set_visible(true);
                            f.status.set_label(&gettext("Waiting for your phone…"));
                        }
                    }
                ),
            );
        }
        // Not forever: Packet's Wi-Fi pauses the computer's own.
        glib::timeout_add_seconds_local_once(
            180,
            clone!(
                #[weak(rename_to = this)]
                self,
                move || {
                    let waiting = this
                        .imp()
                        .faster
                        .borrow()
                        .as_ref()
                        .is_some_and(|f| f.session == session && f.phase == Phase::Waiting);
                    if waiting {
                        tracing::info!("No phone joined Packet's Wi-Fi in time");
                        this.faster_end();
                    }
                }
            ),
        );
        // The hotspot itself sees the phone join, whether or not its Quick
        // Share answers on the network yet (sending needs that, the setup
        // doesn't).
        let this = self.clone();
        glib::spawn_future_local(async move {
            loop {
                glib::timeout_future_seconds(1).await;
                let stations = {
                    let imp = this.imp();
                    let waiting = imp.faster.borrow().as_ref().is_some_and(|f| {
                        f.session == session && f.phase == Phase::Waiting && !f.on_wifi
                    });
                    if !waiting {
                        return;
                    }
                    match imp.packet_wifi.borrow().as_ref() {
                        Some(wifi) => wifi.stations(),
                        None => return,
                    }
                };
                let stations = tokio_runtime().spawn(stations).await.unwrap_or_default();
                if !stations.is_empty() {
                    tracing::info!(?stations, "A phone is on Packet's Wi-Fi");
                    this.faster_phone_on_wifi(session);
                    return;
                }
            }
        });
    }

    /// The hotspot saw a phone join Packet's Wi-Fi. The phone still checks
    /// the network for a few seconds ("connected without internet") before
    /// it becomes its main one (about 8 s measured): wait for that, then the
    /// setup is done, or the send starts again, over Bluetooth, asking the
    /// phone to move it onto Packet's Wi-Fi. (A phone takes connections on
    /// the network itself only while Quick Share is open on it; if it
    /// answered there, the send goes there instead.)
    fn faster_phone_on_wifi(&self, session: u64) {
        use crate::packet_wifi::Phase;
        let imp = self.imp();
        {
            let mut faster = imp.faster.borrow_mut();
            let Some(f) = faster
                .as_mut()
                .filter(|f| f.session == session && f.phase == Phase::Waiting)
            else {
                return;
            };
            f.on_wifi = true;
            f.joined = Some(std::time::Instant::now());
            _ = imp.settings.set_boolean("packet-wifi-set-up", true);
            f.code_box.set_visible(false);
            f.status.set_markup(&if f.target.is_none() {
                gettext("Your phone is joining Packet's Wi-Fi… If it asks, choose <b>Always</b>.")
            } else {
                gettext("Your phone is joining Packet's Wi-Fi…")
            });
        }
        glib::timeout_add_seconds_local_once(
            crate::packet_wifi::SETTLE_SECS,
            clone!(
                #[weak(rename_to = this)]
                self,
                move || this.faster_phone_settled(session)
            ),
        );
    }

    fn faster_phone_settled(&self, session: u64) {
        use crate::packet_wifi::Phase;
        let imp = self.imp();
        let target = {
            let mut faster = imp.faster.borrow_mut();
            let Some(f) = faster
                .as_mut()
                .filter(|f| f.session == session && f.phase == Phase::Waiting)
            else {
                return;
            };
            match f.target.clone() {
                None => {
                    f.phase = Phase::Joined;
                    f.status.set_label(&gettext(
                        "Your phone joined Packet's Wi-Fi. When a send is slow, it can switch \
                        to it.",
                    ));
                    f.dialog.set_response_label("close", &gettext("Done"));
                    None
                }
                Some(t) => {
                    f.phase = Phase::Sending;
                    Some((t, f.dialog.clone(), f.dialog_open.get(), f.lan_addr.clone()))
                }
            }
        };
        if let Some((t, dialog, open, lan_addr)) = target {
            if open {
                let _ = dialog.close();
            }
            let addr = match lan_addr {
                Some(addr) => {
                    tracing::info!("The phone settled on Packet's Wi-Fi, sending there");
                    addr
                }
                None => {
                    tracing::info!(
                        "The phone settled on Packet's Wi-Fi, sending over Bluetooth to move there"
                    );
                    t.id.clone()
                }
            };
            self.faster_send(t, addr);
        }
    }

    /// A device found while looking on Packet's own Wi-Fi: the phone that
    /// joined it. Never shown in the device list (it's the same phone).
    /// True if it was one of those.
    fn faster_on_endpoint(&self, ei: &rqs_lib::EndpointInfo) -> bool {
        use crate::packet_wifi::Phase;
        let imp = self.imp();
        // On Packet's Wi-Fi now, or seen there before (an update or a goodbye
        // may come without an address). Seen before doesn't mean handled: it
        // may have joined an earlier time. Only a wait for it acts on it.
        let ours = imp.packet_wifi_ids.borrow().contains(&ei.id)
            || match (ei.ip.as_deref(), imp.packet_wifi.borrow().as_ref()) {
                (Some(ip), Some(wifi)) => wifi.has_address(ip),
                _ => false,
            };
        if !ours {
            return false;
        }
        imp.packet_wifi_ids.borrow_mut().insert(ei.id.clone());
        if ei.present.is_none() {
            // Gone from there (for now; no `present` is how a device that
            // left is announced): don't send there when it settles.
            if let Some(f) = imp.faster.borrow_mut().as_mut() {
                if f.phase == Phase::Waiting {
                    f.lan_addr = None;
                }
            }
            return true;
        }
        let (Some(ip), Some(port)) = (ei.ip.clone(), ei.port.clone()) else {
            return true;
        };
        let name = ei.name.clone().unwrap_or_default();
        tracing::info!(name = %name, ip = %ip, "A phone answers on Packet's Wi-Fi");
        crate::packet_wifi::remember_phone(&imp.settings, &name);
        // Answered before Packet's Wi-Fi is the phone's main network: the
        // send waits until then (it would stay slow), see the session's
        // `joined`. Not seen joining yet: it joined just now.
        let mut joined_now = None;
        let target = {
            let mut faster = imp.faster.borrow_mut();
            let Some(f) = faster.as_mut().filter(|f| f.phase == Phase::Waiting) else {
                return true;
            };
            match f.target.clone() {
                Some(t) => {
                    let settled = f.joined.is_some_and(|j| {
                        j.elapsed()
                            >= std::time::Duration::from_secs(
                                crate::packet_wifi::SETTLE_SECS.into(),
                            )
                    });
                    if settled {
                        f.phase = Phase::Sending;
                        Some((t, f.dialog.clone(), f.dialog_open.get()))
                    } else {
                        tracing::info!("Sending there once the phone has settled on it");
                        f.lan_addr = Some(format!("{ip}:{port}"));
                        if !f.on_wifi {
                            joined_now = Some(f.session);
                        }
                        None
                    }
                }
                None => {
                    f.phase = Phase::Joined;
                    f.code_box.set_visible(false);
                    f.status.set_label(&gettext(
                        "Your phone joined Packet's Wi-Fi. When a send is slow, it can switch \
                        to it.",
                    ));
                    f.dialog.set_response_label("close", &gettext("Done"));
                    None
                }
            }
        };
        if let Some(session) = joined_now {
            self.faster_phone_on_wifi(session);
        }
        if let Some((t, dialog, open)) = target {
            if open {
                let _ = dialog.close();
            }
            self.faster_send(t, format!("{ip}:{port}"));
        }
        true
    }

    /// The same files again, to the phone on Packet's Wi-Fi, shown on the
    /// same device card.
    fn faster_send(&self, t: crate::packet_wifi::FasterTarget, addr: String) {
        let imp = self.imp();
        tracing::info!(id = %t.id, addr = %addr, "Sending again over Packet's Wi-Fi");
        let cache = imp.send_transfers_id_cache.clone();
        let card_id = t.id.clone();
        glib::spawn_future_local(async move {
            if let Some(item) = cache.lock().await.get(&card_id) {
                item.set_transfer_state(TransferState::Connecting);
            }
        });
        let payload_sender = imp.payload_sender.clone();
        let send = rqs_lib::SendInfo {
            id: t.id,
            name: t.name,
            addr,
            ob: rqs_lib::OutboundPayload::Files(t.files),
        };
        tokio_runtime().spawn(async move {
            let mut guard = payload_sender.lock().await;
            let Some(sender) = guard.as_mut() else {
                tracing::error!("Packet's service isn't running, can't send");
                return;
            };
            _ = sender
                .send(send)
                .await
                .inspect_err(|err| tracing::error!(%err, "Couldn't start the send"));
        });
    }

    /// Follows the send "Make it faster" stops, then the one it starts.
    fn faster_on_send_event(&self, id: &str, msg: &rqs_lib::channel::MessageClient) {
        use crate::packet_wifi::Phase;
        use rqs_lib::TransferState as S;
        let ended = matches!(
            msg.state,
            Some(S::Finished | S::Cancelled | S::Rejected | S::Disconnected)
        );
        if !ended {
            return;
        }
        let phase = {
            let faster = self.imp().faster.borrow();
            match faster.as_ref() {
                Some(f) if f.target.as_ref().is_some_and(|t| t.id == id) => f.phase,
                _ => return,
            }
        };
        match phase {
            Phase::Stopping => self.faster_start_wifi(),
            Phase::Sending => {
                tracing::info!(id, "The send over Packet's Wi-Fi ended");
                self.faster_end();
            }
            _ => {}
        }
    }

    /// Ends "Make it faster": closes its message, stops Packet's Wi-Fi (the
    /// computer gets its own Wi-Fi back) and stops looking on it.
    fn faster_end(&self) {
        use crate::packet_wifi::Phase;
        let imp = self.imp();
        let Some(f) = imp.faster.borrow_mut().take() else {
            return;
        };
        // First of all: the computer gets its own Wi-Fi back.
        let wifi = imp.packet_wifi.borrow_mut().take();
        if let Some(wifi) = wifi {
            tracing::info!("Stopping Packet's Wi-Fi");
            _ = tokio_runtime().spawn_blocking(move || drop(wifi));
        }
        rqs_lib::set_look_on_packet_wifi(false);
        // close(), not force_close(): shown without the window (from the
        // panel) the message has a window of its own, and force_close()
        // leaves the message pointing at that window after it's gone; Packet
        // crashed in GTK when it let go of the message later.
        if f.dialog_open.get() {
            let _ = f.dialog.close();
        }
        if f.phase != Phase::Sending {
            if let Some(on_abort) = f.on_abort {
                on_abort();
            }
        }
        if imp.is_mdns_discovery_on.get() {
            self.start_mdns_discovery(Some(true));
        }
    }

    fn send_quietly_to(&self, info: objects::EndpointInfo, payload: rqs_lib::OutboundPayload) {
        let imp = self.imp();
        let id = info.id.clone();
        let ready = imp
            .payload_sender
            .try_lock()
            .map(|it| it.is_some())
            .unwrap_or(true);
        if !ready {
            self.set_api_transfer(
                &id,
                gettext("Packet is still starting · try again in a moment"),
                0.0,
                true,
            );
            return;
        }
        let target = match &payload {
            rqs_lib::OutboundPayload::Files(files) => Some(crate::packet_wifi::FasterTarget {
                id: id.clone(),
                name: info
                    .name
                    .clone()
                    .unwrap_or_else(|| gettext("Unknown device")),
                files: files.clone(),
            }),
            _ => None,
        };
        let this = self.clone();
        let this2 = self.clone();
        let cancelled_id = id.clone();
        self.before_send(
            target,
            move || this.send_quietly_now(info, payload),
            move || this2.set_api_transfer(&cancelled_id, gettext("Canceled"), 0.0, true),
        );
    }

    fn send_quietly_now(&self, info: objects::EndpointInfo, payload: rqs_lib::OutboundPayload) {
        let imp = self.imp();
        let id = info.id.clone();
        // The phone changes its Bluetooth address now and then: the send may
        // need the search to find it again.
        self.start_mdns_discovery(None);
        self.stop_search_later();
        tracing::info!(id, "Sending from the panel");
        // Shown right away, before the first news from the send.
        imp.api_connecting.borrow_mut().insert(id.clone());
        self.set_api_transfer(&id, connecting_text(), 0.0, false);
        self.start_connecting_timer();
        let send = rqs_lib::SendInfo {
            id: info.id.clone(),
            name: info
                .name
                .clone()
                .unwrap_or_else(|| gettext("Unknown device")),
            addr: format!(
                "{}:{}",
                info.ip.clone().unwrap_or_default(),
                info.port.clone().unwrap_or_default()
            ),
            ob: payload,
        };
        imp.api_unsent.borrow_mut().insert(id.clone());
        imp.quiet_sends
            .borrow_mut()
            .insert(id, (send.clone(), false));
        self.queue_send(send);
    }

    fn queue_send(&self, send: rqs_lib::SendInfo) {
        let imp = self.imp();
        tokio_runtime().spawn(clone!(
            #[weak(rename_to = payload_sender)]
            imp.payload_sender,
            async move {
                if let Some(sender) = payload_sender.lock().await.as_mut() {
                    _ = sender
                        .send(send)
                        .await
                        .inspect_err(|err| tracing::error!(%err, "Sending from the panel"));
                }
            }
        ));
    }

    /// Something the panel applet asked for.
    fn handle_api_command(&self, cmd: crate::dbus::ApiCommand) {
        use crate::dbus::ApiCommand;
        let imp = self.imp();
        let service_up = imp
            .root_stack
            .visible_child_name()
            .is_some_and(|n| n == "main_page");
        imp.applet_seen.set(true);
        match cmd {
            ApiCommand::ShowWindow => self.present(),
            ApiCommand::RunSetup => self.run_setup_quietly(),
            ApiCommand::Quit => {
                imp.should_quit.set(true);
                self.close();
                // Whatever is left (a dialog, a stuck task): Quit means quit.
                glib::timeout_add_seconds_local_once(3, || std::process::exit(0));
            }
            ApiCommand::Respond(_id, accept) => {
                let guard = imp.receive_transfer_cache.blocking_lock();
                if let Some(cached) = guard.as_ref() {
                    cached.state.set_user_action(Some(if accept {
                        UserAction::ConsentAccept
                    } else {
                        UserAction::ConsentDecline
                    }));
                }
            }
            // From the panel: pick files and send without showing the window.
            ApiCommand::SendFiles(id) => self.pick_and_send_quietly(id),
            ApiCommand::SendPaths(id, paths) => {
                if !paths.is_empty() {
                    self.send_quietly(&id, rqs_lib::OutboundPayload::Files(paths));
                }
            }
            ApiCommand::SendText(id) => self.send_text_to(id),
            ApiCommand::Search(on) => {
                imp.applet_searching.set(on);
                imp.search_gen.set(imp.search_gen.get() + 1);
                if on && !imp.setup_running.get() {
                    // The helper may have changed (an update): check again.
                    self.update_fast_transfer_setup_row();
                }
                if !service_up {
                    return;
                }
                if on {
                    // A fresh search only now and then, and never during a
                    // send: each restart drops what Bluetooth was doing
                    // (opening the dropdown a few times broke sends).
                    let stale = imp
                        .search_started
                        .get()
                        .is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(90));
                    if !imp.is_mdns_discovery_on.get() {
                        self.start_mdns_discovery(None);
                    } else if stale && !rqs_lib::hdl::sending() {
                        self.start_mdns_discovery(Some(true));
                    }
                } else {
                    // Not right away: a send started from the dropdown (which
                    // closes it) still needs the search to find the phone.
                    self.stop_search_later();
                }
            }
            ApiCommand::Cancel(id) => {
                // Waiting to try again: nothing runs yet, just don't retry.
                if imp.retry_wait.borrow_mut().remove(&id).is_some() {
                    imp.api_unsent.borrow_mut().remove(&id);
                    imp.quiet_sends.borrow_mut().remove(&id);
                    self.set_api_transfer(&id, gettext("Canceled"), 0.0, true);
                    return;
                }
                let mut guard = imp.rqs.blocking_lock();
                if let Some(rqs) = guard.as_mut() {
                    _ = rqs
                        .message_sender
                        .send(rqs_lib::channel::ChannelMessage {
                            id,
                            msg: rqs_lib::channel::Message::Lib {
                                action: rqs_lib::channel::TransferAction::TransferCancel,
                            },
                        })
                        .inspect_err(|err| tracing::error!(%err));
                }
            }
        }
    }

    fn close_quick_send(&self) {
        let win = self.imp().quick_send_window.borrow().clone();
        if let Some(win) = win {
            win.close();
        }
    }

    fn close_recipients_dialog(&self) {
        let imp = self.imp();

        if !imp.is_recipients_dialog_opened.get() {
            return;
        }

        // is_recipients_dialog_opened is set in `closed` signal handler
        imp.select_recipients_dialog.close();
    }

    fn setup_status_pages(&self) {
        let imp = self.imp();

        let clipboard = self.clipboard();
        imp.rqs_error_copy_button.connect_clicked(clone!(
            #[weak]
            imp,
            move |button| {
                button.set_sensitive(false);
                glib::spawn_future_local(clone!(
                    #[weak]
                    imp,
                    #[weak]
                    button,
                    #[weak]
                    clipboard,
                    async move {
                        let logs = tokio_runtime()
                            .spawn_blocking(move || -> anyhow::Result<_> {
                                Ok(fs_err::read_to_string(packet_log_path())?)
                            })
                            .await
                            .map_err(|err| anyhow::anyhow!(err))
                            .and_then(|it| it)
                            .map_err(|err| err.context(gettext("Failed to retrieve the logs")))
                            .inspect_err(|err| tracing::warn!("{err:#}"));

                        match logs {
                            Ok(logs) => {
                                clipboard.set_text(&logs);

                                add_toast(
                                    imp.obj().upcast_ref(),
                                    adw::Toast::new(&gettext("Copied log to clipboard")),
                                );
                            }
                            Err(err) => {
                                add_toast(
                                    imp.obj().upcast_ref(),
                                    adw::Toast::new(&err.to_string()),
                                );
                            }
                        };

                        button.set_sensitive(true);
                    }
                ));
            }
        ));
        imp.rqs_error_retry_button.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| {
                this.restart_rqs_service();
            }
        ));
    }

    fn setup_main_page(&self) {
        let imp = self.imp();

        // Visible or hidden, right on the main window (same setting as in
        // Preferences and the panel).
        imp.settings
            .bind(
                "device-visibility",
                &imp.bottom_bar_visibility_switch.get(),
                "active",
            )
            .build();

        // On COSMIC the window can go to the panel (the Packet applet, or
        // opening Packet again, brings it back).
        imp.hide_to_panel_button.set_visible(on_cosmic());
        // On COSMIC the panel applet starts Packet: no separate Auto Start.
        imp.auto_start_switch.set_visible(!on_cosmic());
        if on_cosmic() && imp.settings.boolean("auto-start") {
            // The applet does it now: drop the old login entry.
            _ = set_autostart(false);
            let _g =
                SignalBlockGuard::new(&*imp.auto_start_switch, &imp.auto_start_switch_handler_id);
            _ = imp.settings.set_boolean("auto-start", false);
        }
        imp.hide_to_panel_button.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| {
                this.set_visible(false);
            }
        ));

        // Nearby tiles: look for devices only while the window is shown.
        self.connect_visible_notify(|win| {
            let service_up = win
                .imp()
                .root_stack
                .visible_child_name()
                .is_some_and(|n| n == "main_page");
            if !service_up {
                return;
            }
            if win.is_visible() {
                // A fresh search each time the window shows: one started
                // at login (Auto Start) may have found nothing for hours.
                win.start_mdns_discovery(Some(true));
            } else if !win.imp().is_recipients_dialog_opened.get()
                && win.imp().quick_send_window.borrow().is_none()
                && !win.imp().applet_searching.get()
            {
                win.stop_mdns_discovery();
            }
        });

        imp.main_add_files_button.connect_clicked(clone!(
            #[weak]
            imp,
            move |_| {
                imp.manage_files_model.remove_all();
                imp.obj().add_files_via_dialog();
            }
        ));

        let files_drop_target = gtk::DropTarget::builder()
            .name("add-files-drop-target")
            .actions(gdk::DragAction::COPY)
            .formats(&gdk::ContentFormats::for_type(gdk::FileList::static_type()))
            .build();
        imp.main_nav_content
            .get()
            .add_controller(files_drop_target.clone());
        files_drop_target.connect_drop(clone!(
            #[weak]
            imp,
            #[upgrade_or]
            false,
            move |_, value, _, _| {
                imp.manage_files_model.remove_all();
                if let Ok(file_list) = value.get::<gdk::FileList>() {
                    imp.obj()
                        .handle_added_files_to_send(&imp.manage_files_model, file_list.files());
                }

                false
            }
        ));

        // Ctrl+V on main page
        let key_controller = gtk::EventControllerKey::new();
        key_controller.connect_key_pressed(clone!(
            #[weak]
            imp,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, modifier| {
                let is_ctrl_v = (key == gdk::Key::v || key == gdk::Key::V)
                    && modifier.contains(gdk::ModifierType::CONTROL_MASK)
                    && !modifier.contains(gdk::ModifierType::ALT_MASK);

                if !is_ctrl_v {
                    return glib::Propagation::Proceed;
                }

                let clipboard = imp.obj().clipboard();
                glib::spawn_future_local(clone!(
                    #[weak]
                    imp,
                    async move {
                        let formats = clipboard.formats();
                        if (formats.contains_type(gdk::FileList::static_type())
                            || formats.contain_mime_type("text/uri-list")
                            || formats.contain_mime_type("x-special/gnome-copied-files"))
                            && let Ok(value) = clipboard
                                .read_value_future(
                                    gdk::FileList::static_type(),
                                    glib::Priority::default(),
                                )
                                .await
                            && let Ok(file_list) = value.get::<gdk::FileList>()
                        {
                            imp.manage_files_model.remove_all();
                            imp.obj().handle_added_files_to_send(
                                &imp.manage_files_model,
                                file_list.files(),
                            );
                        } else if formats.contains_type(gdk::Texture::static_type())
                            && let Ok(Some(texture)) = clipboard.read_texture_future().await
                        {
                            // Don't need cleanup since it's always the same path.
                            let path = std::env::temp_dir().join("Pasted image.png");
                            if texture.save_to_png(&path).is_ok() {
                                imp.manage_files_model.remove_all();
                                imp.obj().handle_added_files_to_send(
                                    &imp.manage_files_model,
                                    vec![gio::File::for_path(&path)],
                                );
                            }
                        } else if let Some(text) = clipboard.read_text_future().await.ok().flatten()
                            && !text.is_empty()
                        {
                            imp.share_text_view.buffer().set_text(&text);
                            imp.main_nav_view.push_by_tag("share_text_nav_page");
                            imp.share_text_view.grab_focus();
                        }
                    }
                ));

                return glib::Propagation::Stop;
            }
        ));
        imp.main_nav_page.add_controller(key_controller);
    }

    fn setup_manage_files_page(&self) {
        let imp = self.imp();

        imp.manage_files_add_files_button.connect_clicked(clone!(
            #[weak]
            imp,
            move |_| {
                imp.obj().add_files_via_dialog();
            }
        ));
        imp.bottom_bar_send_button.connect_clicked(clone!(
            #[weak]
            imp,
            move |_| {
                if let Some(tag) = imp.main_nav_view.visible_page_tag()
                    && tag == "share_text_nav_page"
                {
                    let buffer = imp.share_text_view.buffer();
                    let text = buffer
                        .text(&buffer.start_iter(), &buffer.end_iter(), false)
                        .to_string();

                    let text_type = if is_url(&text) {
                        rqs_lib::TextPayloadType::Url
                    } else {
                        rqs_lib::TextPayloadType::Text
                    };

                    *imp.send_text.borrow_mut() = Some((text, text_type));
                }

                let target = imp.pending_target.borrow_mut().take();
                imp.obj().present_recipients_dialog_for(target);
            }
        ));

        let manage_files_add_drop_target = gtk::DropTarget::builder()
            .name("manage-files-add-drop-target")
            .actions(gdk::DragAction::COPY)
            .formats(&gdk::ContentFormats::for_type(gdk::FileList::static_type()))
            .build();
        imp.manage_files_nav_content
            .get()
            .add_controller(manage_files_add_drop_target.clone());
        manage_files_add_drop_target.connect_drop(clone!(
            #[weak]
            imp,
            #[upgrade_or]
            false,
            move |_, value, _, _| {
                if let Ok(file_list) = value.get::<gdk::FileList>() {
                    imp.obj()
                        .handle_added_files_to_send(&imp.manage_files_model, file_list.files());
                }

                false
            }
        ));

        // TODO: Improve keyboard accessibility, make elements that can't be
        // activated non-focusable

        imp.manage_files_listbox.bind_model(
            Some(&imp.manage_files_model),
            clone!(
                #[weak]
                imp,
                #[upgrade_or]
                adw::Bin::new().into(),
                move |model| {
                    let model_item = model.downcast_ref::<gio::File>().unwrap();
                    let widget =
                        widgets::create_file_card(&imp.obj(), &imp.manage_files_model, model_item);

                    // TODO: Should focusable be false too since it adds unnecessary steps in keyboard navigation?
                    let row = gtk::ListBoxRow::new();
                    row.set_activatable(false);
                    row.set_child(Some(&widget));

                    row.into()
                }
            ),
        );

        imp.select_recipients_dialog.connect_closed(clone!(
            #[weak]
            imp,
            move |_| {
                imp.is_recipients_dialog_opened.set(false);
                // Keep looking: the main page shows nearby devices too.
                if !imp.obj().is_visible() {
                    imp.obj().stop_mdns_discovery();
                }
                *imp.send_text.borrow_mut() = None;
            }
        ));
    }

    fn setup_recipient_page(&self) {
        let imp = self.imp();

        imp.recipient_listbox.bind_model(
            Some(&imp.recipient_model),
            clone!(
                #[weak]
                imp,
                #[upgrade_or]
                adw::Bin::new().into(),
                move |obj| {
                    let model_item = obj.downcast_ref::<SendRequestState>().unwrap();
                    widgets::create_recipient_card(
                        &imp.obj(),
                        &imp.recipient_model,
                        model_item,
                        Some(()),
                    )
                    .into()
                }
            ),
        );
        imp.recipient_listbox.connect_row_activated(clone!(
            #[weak]
            imp,
            move |obj, row| {
                widgets::handle_recipient_card_clicked(&imp.obj(), &obj, &row);
            }
        ));
        imp.recipient_model.connect_items_changed(clone!(
            #[weak]
            imp,
            move |model, _, _, _| {
                if model.n_items() == 0 {
                    imp.loading_recipients_box.set_visible(true);
                    imp.recipients_help_button.set_visible(true);
                    imp.recipient_listbox.set_visible(false);
                } else {
                    imp.loading_recipients_box.set_visible(false);
                    imp.recipients_help_button.set_visible(false);
                    imp.recipient_listbox.set_visible(true);
                }
            }
        ));

        imp.recipients_help_button
            .action_set_enabled("menu.popup", false);
        imp.recipients_help_button
            .action_set_enabled("clipboard.copy", false);
        imp.recipients_help_button.connect_activate_link(clone!(
            #[weak]
            imp,
            #[upgrade_or]
            true.into(),
            move |_| {
                imp.help_dialog
                    .present(imp.obj().root().and_downcast_ref::<Window>());

                true.into()
            }
        ));

        imp.select_recipient_refresh_button.connect_clicked(clone!(
            #[weak]
            imp,
            move |_| {
                tracing::info!("Refreshing recipients");

                {
                    let mut recipients_to_remove = imp
                        .recipient_model
                        .iter::<SendRequestState>()
                        .enumerate()
                        .filter_map(|(pos, it)| it.ok().and_then(|it| Some((pos, it))))
                        .filter(|(_, it)| match it.transfer_state() {
                            TransferState::Queued
                            | TransferState::Connecting
                            | TransferState::RequestedForConsent
                            | TransferState::OngoingTransfer => false,
                            TransferState::AwaitingConsentOrIdle
                            | TransferState::Failed
                            | TransferState::Done => true,
                        })
                        .collect::<Vec<_>>();
                    recipients_to_remove.sort_by_key(|(pos, _)| *pos);

                    let mut items_removed = 0;
                    let mut guard = imp.send_transfers_id_cache.blocking_lock();
                    for (pos, obj) in recipients_to_remove {
                        let actual_pos = pos - items_removed;

                        imp.recipient_model.remove(actual_pos as u32);
                        let removed_model_item = guard.remove(&obj.endpoint_info().id);
                        items_removed += 1;

                        tracing::debug!(
                            endpoint_info = %obj.endpoint_info(),
                            last_state = ?(
                                obj.transfer_state(),
                                &obj.event()
                                    .as_ref()
                                    .and_then(|it| it.msg.as_client())
                                    .as_ref()
                                    .map(|msg| &msg.state),
                            ),
                            model_item_pos = actual_pos,
                            was_model_item_cached = removed_model_item.is_some(),
                            "Removed recipient card"
                        );
                    }
                }

                imp.obj().stop_mdns_discovery();
                imp.obj().start_mdns_discovery(None);
            }
        ));
    }

    async fn on_visibility_changed(&self, visibility: bool) {
        let imp = self.imp();

        self.bottom_bar_status_indicator_ui_update(visibility);

        if let Some(rqs) = imp.rqs.lock().await.as_mut() {
            let visibility = if visibility {
                rqs_lib::Visibility::Visible
            } else {
                rqs_lib::Visibility::Invisible
            };

            rqs.change_visibility(visibility);
        } else {
            tracing::warn!("Couldn't set device visibility due RQS not being set");
        }
    }

    fn setup_share_text_page(&self) {
        let imp = self.imp();

        imp.main_share_text_button.connect_clicked(clone!(
            #[weak]
            imp,
            move |_| {
                // Invoke callback on changed event to refresh state
                imp.share_text_view
                    .buffer()
                    .emit_by_name::<()>("changed", &[]);

                imp.main_nav_view.push_by_tag("share_text_nav_page");
                imp.share_text_view.grab_focus();
            }
        ));

        imp.paste_text_button.connect_clicked(clone!(
            #[weak]
            imp,
            move |_| {
                let clipboard = imp.obj().clipboard();
                glib::spawn_future_local(clone!(
                    #[weak]
                    imp,
                    async move {
                        if let Some(text) = clipboard.read_text_future().await.ok().flatten() {
                            imp.share_text_view.buffer().set_text(&text);
                        }
                    }
                ));
            }
        ));

        imp.clear_text_button.connect_clicked(clone!(
            #[weak]
            imp,
            move |_| {
                imp.share_text_view.buffer().set_text("");
                imp.share_text_view.grab_focus();
            }
        ));

        // TextView buffer validation
        imp.share_text_view.buffer().connect_changed(clone!(
            #[weak]
            imp,
            move |buffer| {
                let char_count = buffer.char_count();
                let is_valid = char_count > 0 && char_count <= Self::MAX_TEXT_PAYLOAD_CHARS;

                imp.clear_text_button.set_sensitive(char_count > 0);
                if let Some(tag) = imp.main_nav_view.visible_page_tag()
                    && tag == "share_text_nav_page"
                {
                    imp.bottom_bar_send_button.set_sensitive(is_valid);
                }
                imp.share_text_counter.set_label(&format!(
                    "{} / {}",
                    char_count,
                    Self::MAX_TEXT_PAYLOAD_CHARS
                ));

                if char_count > Self::MAX_TEXT_PAYLOAD_CHARS {
                    imp.share_text_counter.add_css_class("error");
                } else {
                    imp.share_text_counter.remove_css_class("error");
                }
            }
        ));

        // Ctrl+Return
        let key_controller = gtk::EventControllerKey::new();
        key_controller.connect_key_pressed(clone!(
            #[weak]
            imp,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, modifier| {
                if (key == gdk::Key::Return || key == gdk::Key::KP_Enter)
                    && modifier.contains(gdk::ModifierType::CONTROL_MASK)
                {
                    if imp.bottom_bar_send_button.is_sensitive() {
                        imp.bottom_bar_send_button.emit_clicked();
                        return glib::Propagation::Stop;
                    }
                }
                glib::Propagation::Proceed
            }
        ));
        imp.share_text_view.add_controller(key_controller);
    }

    fn bottom_bar_status_indicator_ui_update(&self, is_visible: bool) {
        let imp = self.imp();

        let bluetooth_state = imp.bluetooth_state.get();
        // With transfers over Bluetooth and direct Wi-Fi, no network is needed.
        let network_state = imp.network_state.get()
            || (bluetooth_state && imp.settings.boolean("offline-transfers"));

        if network_state && bluetooth_state {
            if is_visible {
                imp.bottom_bar_title.set_label(&gettext("Ready"));
                imp.bottom_bar_title.add_css_class("accent");
                imp.bottom_bar_image
                    .set_icon_name(Some("network-available-symbolic"));
                imp.bottom_bar_image.add_css_class("accent");
                imp.bottom_bar_caption.set_label(
                    &formatx!(
                        gettext("Visible as {:?}"),
                        imp.obj().get_device_name_state().as_str()
                    )
                    .unwrap_or_else(|_| "badly formatted locale string".into()),
                );
            } else {
                imp.bottom_bar_title.set_label(&gettext("Invisible"));
                imp.bottom_bar_title.remove_css_class("accent");
                imp.bottom_bar_image
                    .set_icon_name(Some("eye-not-looking-symbolic"));
                imp.bottom_bar_image.remove_css_class("accent");
                imp.bottom_bar_caption
                    .set_label(&gettext("No new devices can share with you"));
            };
        } else {
            imp.bottom_bar_image
                .set_icon_name(Some("horizontal-arrows-long-x-symbolic"));
            imp.bottom_bar_title.set_label(&gettext("Disconnected"));
            imp.bottom_bar_image.remove_css_class("accent");
            imp.bottom_bar_title.remove_css_class("accent");

            if !network_state && !bluetooth_state {
                imp.bottom_bar_caption
                    .set_label(&gettext("Connect to Wi-Fi and turn on Bluetooth"));
            } else if !network_state && bluetooth_state {
                imp.bottom_bar_caption
                    .set_label(&gettext("Connect to Wi-Fi"));
            } else if network_state && !bluetooth_state {
                imp.bottom_bar_caption
                    .set_label(&gettext("Turn on Bluetooth"));
            }
        }
    }

    fn setup_bottom_bar(&self) {
        let imp = self.imp();

        // Switch bottom bar layout b/w "Selected Files" page and other pages
        imp.main_nav_view.connect_visible_page_notify(clone!(
            #[weak]
            imp,
            move |obj| {
                let Some(tag) = obj.visible_page_tag() else {
                    return;
                };

                match tag.as_str() {
                    "manage_files_nav_page" | "share_text_nav_page" => {
                        imp.bottom_bar_status.set_halign(gtk::Align::Start);
                        imp.bottom_bar_status_top.set_halign(gtk::Align::Start);
                        imp.bottom_bar_caption.set_xalign(0.);
                        imp.bottom_bar_spacer.set_visible(true);

                        imp.bottom_bar_send_button.set_visible(true);
                    }
                    _ => {
                        imp.bottom_bar_status.set_halign(gtk::Align::Center);
                        imp.bottom_bar_status_top.set_halign(gtk::Align::Center);
                        imp.bottom_bar_caption.set_xalign(0.5);
                        imp.bottom_bar_spacer.set_visible(false);

                        imp.bottom_bar_send_button.set_visible(false);
                    }
                }

                match tag.as_str() {
                    "manage_files_nav_page" => {
                        imp.bottom_bar_send_button.set_sensitive(true);
                    }
                    "share_text_nav_page" => {
                        let char_count = imp.share_text_view.buffer().char_count();
                        let is_valid = char_count > 0 && char_count <= Self::MAX_TEXT_PAYLOAD_CHARS;

                        imp.bottom_bar_send_button.set_sensitive(is_valid);
                    }
                    _ => {}
                };
            }
        ));

        self.bottom_bar_status_indicator_ui_update(imp.device_visibility_switch.is_active());
        imp.device_visibility_switch.connect_active_notify(clone!(
            #[weak]
            imp,
            move |obj| {
                glib::spawn_future_local(clone!(
                    #[weak]
                    imp,
                    #[weak]
                    obj,
                    async move {
                        imp.obj().on_visibility_changed(obj.is_active()).await;
                    }
                ));
            }
        ));
    }

    fn handle_added_files_to_send(&self, model: &gio::ListStore, files: Vec<gio::File>) -> bool {
        let imp = self.imp();

        tracing::debug!(selected_files = ?files.iter().map(|it| it.path()).collect::<Vec<_>>());

        let (files, is_already_in_model) = Self::filter_added_files(model, files);
        if is_already_in_model {
            return true;
        }

        // TODO: Maybe don't show this if the only filtered out files
        // are the 0 byte sized
        if files.len() == 0 {
            add_toast(
                self.upcast_ref(),
                adw::Toast::new(&gettext("Couldn't open files")),
            );

            false
        } else {
            let file_count = files.len() + model.n_items() as usize;
            imp.manage_files_header.set_title(
                &formatx!(
                    ngettext(
                        // Translators: An e.g. "4 Files"
                        "{} File",
                        "{} Files",
                        file_count as u32
                    ),
                    file_count
                )
                .unwrap_or_else(|_| "badly formatted locale string".into()),
            );

            for file in &files {
                model.append(file);
            }

            let Some(tag) = imp.main_nav_view.visible_page_tag() else {
                return false;
            };

            if &tag != "manage_files_nav_page" {
                imp.main_nav_view.push_by_tag("manage_files_nav_page");
            }

            true
        }
    }

    fn add_files_via_dialog(&self) {
        self.add_files_via_dialog_on(None);
    }

    fn add_files_via_dialog_on(&self, parent: Option<gtk::Window>) {
        let imp = self.imp();
        let parent = parent.unwrap_or_else(|| self.clone().upcast());
        gtk::FileDialog::new().open_multiple(
            Some(&parent),
            None::<&gio::Cancellable>,
            clone!(
                #[weak]
                imp,
                move |files| {
                    if let Ok(files) = files {
                        let mut files_vec = Vec::with_capacity(files.n_items() as usize);
                        for i in 0..files.n_items() {
                            let file = files.item(i).unwrap().downcast::<gio::File>().unwrap();
                            files_vec.push(file);
                        }

                        let added = imp
                            .obj()
                            .handle_added_files_to_send(&imp.manage_files_model, files_vec);
                        let target = imp.pending_target.borrow_mut().take();
                        if added && let Some(id) = target {
                            imp.obj().close_quick_send();
                            imp.obj().present();
                            imp.obj().present_recipients_dialog_for(Some(id));
                        }
                    } else {
                        // Cancelled: forget the tapped device.
                        imp.pending_target.borrow_mut().take();
                    };
                }
            ),
        );
    }

    fn filter_added_files(model: &gio::ListStore, files: Vec<gio::File>) -> (Vec<gio::File>, bool) {
        let files_len = files.len();

        let mut already_included_count = 0usize;
        let filtered_files = files
            .into_iter()
            .filter(|file| {
                file.query_file_type(
                    gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                    gio::Cancellable::NONE,
                ) == gio::FileType::Regular
            })
            .filter(|it| {
                // Don't send 0 byte files
                // Because the rqs_lib expect files

                let file_size = it
                    .query_info(
                        FILE_ATTRIBUTE_STANDARD_SIZE,
                        gio::FileQueryInfoFlags::NONE,
                        gio::Cancellable::NONE,
                    )
                    .map(|it| it.size())
                    .unwrap_or_default();

                file_size != 0
            })
            .filter(|file| {
                for existing_file in model.iter::<gio::File>().filter_map(|it| it.ok()) {
                    if existing_file.parse_name() == file.parse_name() {
                        already_included_count += 1;
                        return false;
                    }
                }

                true
            })
            .collect::<Vec<_>>();

        let is_already_in_model = already_included_count == files_len;
        (filtered_files, is_already_in_model)
    }

    fn start_mdns_discovery(&self, force: Option<bool>) {
        let imp = self.imp();

        if (force.is_some() && force.unwrap_or_default())
            || (force.is_none() && !imp.is_mdns_discovery_on.get())
        {
            tracing::info!(?force, "Starting mDNS discovery task");
            imp.search_started.set(Some(std::time::Instant::now()));

            tokio_runtime().spawn(clone!(
                #[weak(rename_to = mdns_discovery_broadcast_tx)]
                imp.mdns_discovery_broadcast_tx,
                #[weak(rename_to = rqs)]
                imp.rqs,
                async move {
                    let Some(tx) = mdns_discovery_broadcast_tx.lock().await.as_ref().cloned()
                    else {
                        return;
                    };
                    let mut guard = rqs.lock().await;
                    let Some(rqs) = guard.as_mut() else {
                        return;
                    };
                    _ = rqs.discovery(tx).inspect_err(|err| {
                        tracing::error!(
                            err = format!("{err:#}"),
                            "Failed to start mDNS discovery task"
                        )
                    });
                }
            ));

            imp.is_mdns_discovery_on.replace(true);
        }
    }

    fn stop_mdns_discovery(&self) {
        let imp = self.imp();

        if imp.is_mdns_discovery_on.get() {
            tokio_runtime().spawn(clone!(
                #[weak(rename_to = rqs)]
                imp.rqs,
                async move {
                    if let Some(rqs) = rqs.lock().await.as_mut() {
                        rqs.stop_discovery();
                    }
                }
            ));

            imp.is_mdns_discovery_on.replace(false);
        }
    }

    fn is_no_file_being_send(&self) -> bool {
        let imp = self.imp();

        for model_item in imp
            .recipient_model
            .iter::<SendRequestState>()
            .filter_map(|it| it.ok())
        {
            use rqs_lib::TransferState;
            // A request that never got going (the phone wasn't reachable)
            // has no event yet.
            let Some(event) = model_item.event() else {
                continue;
            };
            match event
                .msg
                .as_client_unchecked()
                .state
                .as_ref()
                .unwrap_or(&rqs_lib::TransferState::Initial)
            {
                TransferState::Initial
                | TransferState::Disconnected
                | TransferState::Rejected
                | TransferState::Cancelled
                | TransferState::Finished => {}
                _ => {
                    return false;
                }
            }
        }

        true
    }

    async fn is_no_file_being_received(&self) -> bool {
        let imp = self.imp();
        if let Some(receive_transfer) = imp.receive_transfer_cache.lock().await.as_ref()
            && let Some(event) = receive_transfer.state.event()
        {
            use rqs_lib::TransferState;
            match event
                .msg
                .as_client_unchecked()
                .state
                .as_ref()
                .unwrap_or(&TransferState::Initial)
            {
                TransferState::Initial
                | TransferState::Disconnected
                | TransferState::Rejected
                | TransferState::Cancelled
                | TransferState::Finished => {}
                _ => return false,
            }
        }

        true
    }

    /// Shows the "Set Up" row while the hotspot helper is missing.
    fn update_fast_transfer_setup_row(&self) {
        glib::spawn_future_local(clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                let imp = this.imp();
                let needed = imp.settings.boolean("offline-transfers")
                    && !crate::hotspot_setup::is_ready().await;
                imp.fast_transfer_setup_row.set_visible(needed);
                // Packet's own Wi-Fi uses the same helper.
                imp.packet_wifi_row
                    .set_visible(imp.settings.boolean("offline-transfers") && !needed);
                imp.setup_needed.set(needed);
                this.publish_setup_status();
                if !needed {
                    // Nothing to set up: later hidden starts stay hidden.
                    _ = imp
                        .settings
                        .set_boolean("fast-transfer-setup-offered", true);
                }

                // First start: offer the setup once, if the window is shown
                // (not when started in the background on login).
                if needed
                    && this.is_visible()
                    && !imp.settings.boolean("fast-transfer-setup-offered")
                {
                    _ = imp
                        .settings
                        .set_boolean("fast-transfer-setup-offered", true);
                    this.present_fast_transfer_setup_dialog(this.upcast_ref());
                }
            }
        ));
    }

    /// Explains the one-time setup and why it asks for the password, then
    /// runs it. `toast_widget` decides where the result toast shows.
    fn present_fast_transfer_setup_dialog(&self, toast_widget: &gtk::Widget) {
        let dialog = adw::Dialog::builder()
            .title(&gettext("Set Up Fast Transfers"))
            .content_width(380)
            .build();

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_top(12)
            .margin_bottom(24)
            .margin_start(24)
            .margin_end(24)
            .build();

        let badge = gtk::Image::builder()
            .icon_name("packet-send-symbolic")
            .pixel_size(32)
            .halign(gtk::Align::Start)
            .css_classes(["setup-badge"])
            .build();
        content.append(&badge);
        content.append(
            &gtk::Label::builder()
                .label(&gettext("Send files to phones nearby"))
                .halign(gtk::Align::Start)
                .wrap(true)
                .css_classes(["title-2"])
                .build(),
        );
        content.append(
            &gtk::Label::builder()
                .label(&gettext(
                    "No pairing and no shared Wi-Fi. Packet finds the phone over \
                    Bluetooth, then moves the files over a direct Wi-Fi link.",
                ))
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .wrap(true)
                .css_classes(["dimmed"])
                .build(),
        );

        let step = |mark: &str, done: bool, title: String, caption: String| {
            let row = gtk::Box::builder()
                .spacing(12)
                .css_classes(["setup-step"])
                .build();
            let mark_label = gtk::Label::builder()
                .label(mark)
                .valign(gtk::Align::Start)
                .css_classes(if done {
                    ["step-mark", "done"]
                } else {
                    ["step-mark", "todo"]
                })
                .build();
            row.append(&mark_label);
            let text = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(2)
                .build();
            text.append(
                &gtk::Label::builder()
                    .label(&title)
                    .halign(gtk::Align::Start)
                    .css_classes(["heading"])
                    .build(),
            );
            text.append(
                &gtk::Label::builder()
                    .label(&caption)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .wrap(true)
                    .css_classes(["caption", "dimmed"])
                    .build(),
            );
            row.append(&text);
            row
        };
        let steps = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_top(10)
            .build();
        steps.append(&step(
            "✓",
            true,
            gettext("Bluetooth is on"),
            gettext("Used to find devices and check the code."),
        ));
        steps.append(&step(
            "2",
            false,
            gettext("Allow fast transfers"),
            gettext(
                "Packet needs your password once, to install the small tool that \
                starts its own Wi-Fi link. You won’t be asked again.",
            ),
        ));
        steps.append(&step(
            "3",
            false,
            gettext("On your phone"),
            gettext("Quick Share visibility set to Everyone, screen on."),
        ));
        content.append(&steps);

        let setup_button = gtk::Button::builder()
            .label(&gettext("Set Up Fast Transfers"))
            .margin_top(14)
            .height_request(44)
            .css_classes(["suggested-action", "pill"])
            .build();
        let later_button = gtk::Button::builder()
            .label(&gettext("Not Now"))
            .css_classes(["flat"])
            .build();
        content.append(&setup_button);
        content.append(&later_button);

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::builder().show_title(false).build());
        toolbar.set_content(Some(&content));
        dialog.set_child(Some(&toolbar));
        dialog.set_default_widget(Some(&setup_button));

        later_button.connect_clicked(clone!(
            #[weak]
            dialog,
            move |_| {
                dialog.close();
            }
        ));

        let parent = toast_widget.clone();
        let toast_widget = toast_widget.clone();
        setup_button.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            #[weak]
            dialog,
            move |_| {
                dialog.close();
                let imp = this.imp();
                imp.fast_transfer_setup_button.set_sensitive(false);
                let toast_widget = toast_widget.clone();
                glib::spawn_future_local(clone!(
                    #[weak]
                    this,
                    async move {
                        let title = match crate::hotspot_setup::run().await {
                            Ok(()) => {
                                tracing::info!("Hotspot helper installed");
                                gettext("Fast transfers are ready")
                            }
                            Err(err) => {
                                tracing::error!(%err, "Hotspot helper setup failed");
                                gettext("Setup didn't finish. You can retry it in Preferences.")
                            }
                        };
                        add_toast(&toast_widget, adw::Toast::new(&title));
                        this.imp().fast_transfer_setup_button.set_sensitive(true);
                        this.update_fast_transfer_setup_row();
                    }
                ));
            }
        ));
        dialog.present(Some(&parent));
    }

    fn restart_rqs_service(&self) -> glib::JoinHandle<()> {
        glib::spawn_future_local(clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                this.imp()
                    .root_stack
                    .set_visible_child_name("loading_service_page");
                _ = this.stop_rqs_service().await;
                _ = this.setup_rqs_service().await;
            }
        ))
    }

    fn stop_rqs_service(&self) -> tokio::task::JoinHandle<()> {
        let imp = self.imp();

        // Abort all looping tasks before closing
        tracing::info!(
            count = imp.looping_async_tasks.borrow().len(),
            "Cancelling looping tasks"
        );
        while let Some(join_handle) = imp.looping_async_tasks.borrow_mut().pop() {
            match join_handle {
                LoopingTaskHandle::Tokio(join_handle) => join_handle.abort(),
                LoopingTaskHandle::Glib(join_handle) => join_handle.abort(),
            }
        }

        let handle = tokio_runtime().spawn(clone!(
            #[weak(rename_to = rqs)]
            imp.rqs,
            async move {
                // Never hang here: the app would sit on "Setting up" forever.
                let stopped = tokio::time::timeout(std::time::Duration::from_secs(8), async {
                    let mut rqs_guard = rqs.lock().await;
                    if let Some(rqs) = rqs_guard.as_mut() {
                        rqs.stop().await;
                    }
                })
                .await;
                match stopped {
                    Ok(()) => tracing::info!("Stopped RQS service"),
                    Err(_) => tracing::warn!("RQS service didn't stop in time; starting anew"),
                }
            }
        ));

        handle
    }

    fn setup_dbus_api(&self) {
        let obj = self.clone();

        let inner = async move || -> anyhow::Result<()> {
            let imp = obj.imp();

            _ = dbus::create_connection(
                obj.get_device_name_state().as_str().to_string(),
                imp.settings.boolean("device-visibility"),
            )
            .await?;

            let handle = glib::spawn_future_local(clone!(
                #[weak]
                imp,
                async move {
                    // IMPORTANT: Keep notice of get() and get_mut() so that it doesn't lead to deadlock
                    let mut visibility_rx = {
                        let iface_ref = dbus::packet_iface().await;
                        iface_ref
                            .get()
                            .await
                            .visibility_rx
                            .clone()
                            .lock_owned()
                            .await
                    };

                    while let Some(extern_visibility) = visibility_rx.recv().await {
                        _ = imp
                            .settings
                            .set_boolean("device-visibility", extern_visibility)
                            .inspect_err(|err| tracing::warn!(%err));
                    }
                }
            ));
            imp.dbus_async_tasks
                .borrow_mut()
                .push(LoopingTaskHandle::Glib(handle));

            // Requests from the COSMIC panel applet.
            let handle = glib::spawn_future_local(clone!(
                #[weak]
                imp,
                async move {
                    let mut command_rx = {
                        let iface_ref = dbus::packet_iface().await;
                        iface_ref.get().await.command_rx.clone().lock_owned().await
                    };
                    while let Some(cmd) = command_rx.recv().await {
                        tracing::info!(?cmd, "Panel applet request");
                        imp.obj().handle_api_command(cmd);
                    }
                }
            ));
            imp.dbus_async_tasks
                .borrow_mut()
                .push(LoopingTaskHandle::Glib(handle));
            imp.obj().update_tray_devices();

            imp.settings
                .connect_changed(None, move |settings, key| match key {
                    "device-visibility" | "device-name" => {
                        let key = key.to_string();
                        glib::spawn_future_local(clone!(
                            #[weak]
                            settings,
                            async move {
                                let iface_ref = dbus::packet_iface().await;
                                let mut iface = iface_ref.get_mut().await;
                                match key.as_str() {
                                    "device-name" => {
                                        iface.device_name =
                                            settings.string(&key).as_str().to_string();
                                        _ = iface
                                            .device_name_changed(iface_ref.signal_emitter())
                                            .await
                                            .inspect_err(|err| tracing::warn!(%err));
                                    }
                                    "device-visibility" => {
                                        iface.visibility = settings.boolean(&key);
                                        _ = iface
                                            .device_visibility_changed(iface_ref.signal_emitter())
                                            .await
                                            .inspect_err(|err| tracing::warn!(%err));
                                    }
                                    _ => {}
                                }
                            }
                        ));
                    }
                    _ => {}
                });

            Ok(())
        };

        glib::spawn_future_local(async move {
            _ = inner()
                .await
                .inspect_err(|err| tracing::error!(%err, "Failed to setup DBus API"));
        });
    }

    fn setup_connection_monitors(&self) {
        let imp = self.imp();

        let initial_network_state = imp.network_monitor.is_network_available();
        imp.network_state.set(initial_network_state);

        // Set initial state
        let (tx, mut network_rx) = watch::channel(initial_network_state);
        imp.network_monitor
            .connect_network_changed(move |monitor, _| {
                _ = tx.send(monitor.is_network_available());
            });

        glib::spawn_future_local(clone!(
            #[weak(rename_to = this)]
            self,
            #[weak(rename_to = dbus_system_conn)]
            imp.dbus_system_conn,
            async move {
                let imp = this.imp();
                let conn = {
                    let conn = zbus::Connection::system().await;
                    *dbus_system_conn.borrow_mut() = conn.clone().ok();
                    conn.unwrap()
                };

                let bluetooth_initial_state = monitors::is_bluetooth_powered(&conn)
                    .await
                    .map_err(|err| {
                        anyhow!(err).context("Failed to get initial Bluetooth powered state")
                    })
                    .inspect_err(|err| {
                        tracing::warn!(fallback = false, "{err:#}",);
                    })
                    .unwrap_or_default();
                imp.bluetooth_state.set(bluetooth_initial_state);

                let (tx, mut bluetooth_rx) = watch::channel(bluetooth_initial_state);
                glib::spawn_future(async move {
                    if let Err(err) = monitors::spawn_bluetooth_power_monitor_task(conn, tx)
                        .await
                        .map_err(|err| anyhow!(err))
                    {
                        tracing::error!(
                            "{:#}",
                            err.context("Failed to spawn the Bluetooth powered state monitor task")
                        );
                    };
                });

                // Update the bottom bar with the initial network and bluetooth states
                this.bottom_bar_status_indicator_ui_update(
                    imp.device_visibility_switch.is_active(),
                );

                glib::spawn_future_local(clone!(
                    #[weak]
                    this,
                    async move {
                        enum ChangedState {
                            Network,
                            Bluetooth,
                        }

                        let imp = this.imp();

                        let mut restart_ctk: Option<CancellationToken> = None;
                        // To prevent unnecessary RQS restart since the initial state seems to always be false.
                        let mut was_online_once = initial_network_state;

                        loop {
                            #[allow(unused)]
                            let mut is_state_changed = None;

                            tokio::select! {
                                Ok(_) = network_rx.changed() => {
                                    let v = *network_rx.borrow_and_update();
                                    let prev = imp.network_state.get();

                                    // Since we get spammed with network change events even though the state hasn't
                                    // changed from before
                                    //
                                    // This also helps keep the logs to a minimum
                                    is_state_changed = (prev != v).then_some(ChangedState::Network);
                                    imp.network_state.set(v);

                                    // When network transitions from offline to online
                                    // With Direct Connection the local network
                                    // isn't used at all, and joining the phone's
                                    // own Wi-Fi during a send flips this: no
                                    // restart then.
                                    let uses_network =
                                        !imp.settings.boolean("offline-transfers");
                                    if uses_network && was_online_once && prev != v && !prev && v {
                                        if let Some(ctk) = restart_ctk.take() {
                                            ctk.cancel();
                                        }

                                        let ctk = CancellationToken::new();
                                        restart_ctk = Some(ctk.clone());

                                        glib::spawn_future_local(clone!(
                                            #[weak]
                                            this,
                                            async move {
                                                tokio::select! {
                                                    _ = ctk.cancelled() => return,
                                                    _ = glib::timeout_future_seconds(2) => {}
                                                }

                                                let mut deferred_once = false;
                                                while !this.is_no_file_being_send()
                                                    || !this.is_no_file_being_received().await
                                                {
                                                    if !deferred_once {
                                                        tracing::info!(
                                                            "Active transfer in progress; \
                                                            deferring RQS restart until transfer completes"
                                                        );
                                                        deferred_once = true;
                                                    }

                                                    tokio::select! {
                                                        _ = ctk.cancelled() => return,
                                                        _ = glib::timeout_future_seconds(1) => {}
                                                    }
                                                }

                                                tracing::info!(
                                                    "Network reconnected; restarting RQS service"
                                                );
                                                _ = this.restart_rqs_service().await;

                                                // A shown window gets discovery back when
                                                // the service starts (for the nearby tiles):
                                                // starting it here too would run it twice.
                                                let was_discovery_on =
                                                    this.imp().is_mdns_discovery_on.get();
                                                if was_discovery_on && !this.is_visible() {
                                                    this.start_mdns_discovery(Some(true));
                                                }
                                            }
                                        ));
                                    }

                                    if v {
                                        was_online_once = true;
                                    }
                                }
                                Ok(_) = bluetooth_rx.changed() => {
                                    let v = *bluetooth_rx.borrow_and_update();
                                    let prev = imp.bluetooth_state.get();

                                    is_state_changed = (prev != v).then_some(ChangedState::Bluetooth);
                                    imp.bluetooth_state.set(v);
                                }
                            };

                            if let Some(changed_state) = is_state_changed {
                                match changed_state {
                                    ChangedState::Network => {
                                        tracing::info!(
                                            network_state = imp.network_state.get(),
                                            "Network state changed"
                                        );
                                    }
                                    ChangedState::Bluetooth => {
                                        tracing::info!(
                                            bluetooth_state = imp.bluetooth_state.get(),
                                            "Bluetooth powered state changed"
                                        );
                                    }
                                }

                                this.bottom_bar_status_indicator_ui_update(
                                    imp.device_visibility_switch.is_active(),
                                );
                            }
                        }
                    }
                ));
            }
        ));
    }

    fn setup_notification_actions_monitor(&self) {
        let imp = self.imp();

        glib::spawn_future_local(clone!(
            #[weak]
            imp,
            async move {
                _ = async move || -> anyhow::Result<()> {
                    let proxy = NotificationProxy::new().await?;

                    let mut action_stream = proxy.receive_action_invoked().await?;
                    loop {
                        let action = action_stream.next().await.context("Stream exhausted")?;
                        tracing::info!(action_name = ?action.name(), id = action.id(), params = ?action.parameter(), "Notification action received");

                        if action.name() == "setup-direct-wifi" {
                            imp.obj().run_setup_quietly();
                            continue;
                        }

                        if let Some(cached_transfer) = imp.receive_transfer_cache.lock().await.as_mut() {
                            match action.name() {
                                "consent-accept" => {
                                    // TODO: Maybe Enum should contain transfer id
                                    // since notifications can outlast the app, might as well
                                    // put some safe guards in place in case we fail to cleanup
                                    // some notification on app close.
                                    //
                                    // But, it doesn't seems like the action that doesn't start with `app.`
                                    // really do anything while the app is closed, so maybe not.
                                    cached_transfer.state.set_user_action(Some(UserAction::ConsentAccept));
                                },
                                "consent-decline" => {
                                    cached_transfer.state.set_user_action(Some(UserAction::ConsentDecline));
                                },
                                "transfer-cancel" => {
                                    cached_transfer.state.set_user_action(Some(UserAction::TransferCancel));
                                },
                                "open-folder" => {
                                    if let Some(param) = action.parameter().get(0).and_then(|it| {
                                        it.downcast_ref::<String>()
                                            .inspect_err(|err| tracing::warn!("{err:#}"))
                                            .ok()
                                    }) {
                                        gtk::FileLauncher::new(Some(&gio::File::for_path(param))).launch(
                                            Some(imp.obj().as_ref()),
                                            None::<&gio::Cancellable>,
                                            move |_| {},
                                        );
                                    }
                                },
                                "copy-text" => {
                                    if let Some(param) = action.parameter().get(0).and_then(|it| {
                                        it.downcast_ref::<String>()
                                            .inspect_err(|err| tracing::warn!("{err:#}"))
                                            .ok()
                                    }) {
                                        let clipboard = imp.obj().clipboard();
                                        clipboard.set_text(&param);
                                    }
                                },
                                // Default actions, etc
                                _ => {},
                            };
                        }
                    }
                }()
                .await
                .inspect_err(|err| tracing::error!("{err:#}"));
            }
        ));
    }

    fn setup_rqs_service(&self) -> glib::JoinHandle<()> {
        let imp = self.imp();

        // Wi-Fi is always paused during a transfer: the fastest way, and
        // independent of whatever network the laptop is on.
        rqs_lib::set_offline_transfers(imp.settings.boolean("offline-transfers"), false);
        // Direct connection on means direct Wi-Fi also on a shared network.
        rqs_lib::set_prefer_direct(imp.settings.boolean("offline-transfers"));

        let is_device_visible = imp.settings.boolean("device-visibility");
        let device_name = self.get_device_name_state();
        let download_path = imp
            .settings
            .string("download-folder")
            .parse::<PathBuf>()
            .unwrap();
        let static_port = imp
            .settings
            .boolean("enable-static-port")
            .then(|| imp.settings.int("static-port-number") as u32);
        let rqs_init_handle = glib::spawn_future_local(clone!(
            #[weak]
            imp,
            async move {
                let _imp = imp.clone();
                if let Err(err) = async move || -> anyhow::Result<()> {
                    let (rqs, run_result) = tokio_runtime()
                        .spawn(async move {
                            tracing::info!(
                                ?device_name,
                                visibility = ?is_device_visible,
                                ?download_path,
                                ?static_port,
                                "Starting RQS service"
                            );

                            let mut rqs = rqs_lib::RQS::new(
                                if is_device_visible {
                                    rqs_lib::Visibility::Visible
                                } else {
                                    rqs_lib::Visibility::Invisible
                                },
                                static_port,
                                Some(download_path),
                                Some(device_name.to_string()),
                            );

                            let run_result = rqs.run().await;
                            (rqs, run_result)
                        })
                        .await?;

                    *imp.rqs.lock().await = Some(rqs);
                    let (mdns_discovery_broadcast_tx, _) =
                        tokio::sync::broadcast::channel::<rqs_lib::EndpointInfo>(10);
                    *imp.mdns_discovery_broadcast_tx.lock().await =
                        Some(mdns_discovery_broadcast_tx);

                    let (payload_sender, ble_receiver) = run_result?;
                    *imp.payload_sender.lock().await = Some(payload_sender);
                    *imp.ble_receiver.lock().await = Some(ble_receiver);

                    imp.root_stack.get().set_visible_child_name("main_page");

                    spawn_rqs_receiver_tasks(&imp);

                    // Look for devices right away, so they show on the main
                    // page (only while the window is shown).
                    if imp.obj().is_visible() {
                        imp.obj().start_mdns_discovery(Some(true));
                    }

                    Ok(())
                }()
                .await
                {
                    let err = err.context("Failed to setup Packet");
                    tracing::error!("{err:#}");

                    _imp.root_stack
                        .get()
                        .set_visible_child_name("rqs_error_status_page");
                }
            }
        ));

        fn spawn_rqs_receiver_tasks(imp: &imp::Window) {
            let (tx, rx) = async_channel::bounded(1);
            let handle = tokio_runtime().spawn(clone!(
                #[weak(rename_to = rqs)]
                imp.rqs,
                async move {
                    let mut rx = rqs
                        .lock()
                        .await
                        .as_ref()
                        .expect("State must be set")
                        .message_sender
                        .subscribe();

                    loop {
                        match rx.recv().await {
                            Ok(channel_message) => {
                                tx.send(channel_message).await.unwrap();
                            }
                            Err(err) => {
                                tracing::error!("{err:#}")
                            }
                        };
                    }
                }
            ));
            imp.looping_async_tasks
                .borrow_mut()
                .push(LoopingTaskHandle::Tokio(handle));

            let handle = glib::spawn_future_local(clone!(
                #[weak]
                imp,
                async move {
                    loop {
                        let channel_message = rx.recv().await.unwrap();

                        if channel_message.msg.as_client().is_none() {
                            // Ignore library messages
                            continue;
                        }

                        tracing::debug!(event = ?channel_message, "Received event on UI thread");

                        let id = &channel_message.id;
                        let client_msg = channel_message.msg.as_client_unchecked();

                        if matches!(client_msg.kind, rqs_lib::channel::TransferKind::Outbound) {
                            imp.obj().update_api_transfer(id, client_msg);
                            imp.obj().watch_send_speed(id, client_msg);
                            imp.obj().faster_on_send_event(id, client_msg);
                        } else {
                            imp.obj().update_api_incoming(id, client_msg);
                        }

                        if matches!(client_msg.kind, rqs_lib::channel::TransferKind::Inbound) {
                            if let Some(toast) = imp.connecting_toast.take() {
                                toast.dismiss();
                            }
                            if client_msg.state
                                == Some(rqs_lib::TransferState::ReceivedConnectionRequest)
                            {
                                let name = client_msg
                                    .metadata
                                    .as_ref()
                                    .and_then(|m| m.source.as_ref())
                                    .map(|s| s.name.clone())
                                    .unwrap_or_else(|| gettext("A device"));
                                let toast = adw::Toast::builder()
                                    .title(
                                        formatx!(gettext("{} is connecting…"), name)
                                            .unwrap_or_default(),
                                    )
                                    .timeout(20)
                                    .build();
                                imp.obj().add_toast(toast.clone());
                                imp.connecting_toast.replace(Some(toast));
                            }
                        }

                        use rqs_lib::TransferState;
                        match client_msg
                            .state
                            .clone()
                            .unwrap_or(rqs_lib::TransferState::Initial)
                        {
                            TransferState::Initial => {}
                            TransferState::ReceivedConnectionRequest => {}
                            TransferState::SentUkeyServerInit => {}
                            TransferState::SentPairedKeyEncryption => {}
                            TransferState::ReceivedUkeyClientFinish => {}
                            TransferState::SentConnectionResponse => {}
                            TransferState::SentPairedKeyResult => {}
                            TransferState::ReceivedPairedKeyResult => {}
                            TransferState::WaitingForUserConsent => {
                                // Receive data transfer requests
                                {
                                    let channel_message = objects::ChannelMessage(channel_message);

                                    let notification_id = glib::uuid_string_random().to_string();
                                    let state =
                                        objects::ReceiveTransferState::new(&channel_message);
                                    let ctk = CancellationToken::new();

                                    widgets::present_receive_transfer_ui(
                                        &imp.obj(),
                                        &state,
                                        notification_id.clone(),
                                        ctk.clone(),
                                    );
                                    *imp.receive_transfer_cache.lock().await =
                                        Some(ReceiveTransferCache {
                                            transfer_id: channel_message.id.to_string(),
                                            notification_id,
                                            state: state,
                                            auto_decline_ctk: ctk,
                                        });
                                }
                            }
                            TransferState::SentUkeyClientInit
                            | TransferState::SentUkeyClientFinish
                            | TransferState::SentIntroduction
                            | TransferState::Disconnected
                            | TransferState::Rejected
                            | TransferState::Cancelled
                            | TransferState::Finished
                            | TransferState::SendingFiles
                            | TransferState::ReceivingFiles => {
                                match client_msg.kind {
                                    rqs_lib::channel::TransferKind::Inbound => {
                                        // Receive
                                        if let Some(cached_transfer) =
                                            imp.receive_transfer_cache.lock().await.as_mut()
                                        {
                                            if !cached_transfer.auto_decline_ctk.is_cancelled() {
                                                // Cancel auto-decline
                                                cached_transfer.auto_decline_ctk.cancel();
                                            }

                                            cached_transfer.state.set_event(
                                                objects::ChannelMessage(channel_message),
                                            );
                                        }
                                    }
                                    rqs_lib::channel::TransferKind::Outbound => {
                                        // Send
                                        let send_transfers_id_cache =
                                            imp.send_transfers_id_cache.lock().await;

                                        if let Some(model_item) = send_transfers_id_cache.get(id) {
                                            model_item.set_event(Some(objects::ChannelMessage(
                                                channel_message,
                                            )));
                                        }
                                    }
                                };
                            }
                        };
                    }
                }
            ));
            imp.looping_async_tasks
                .borrow_mut()
                .push(LoopingTaskHandle::Glib(handle));

            // MDNS discovery receiver
            // Discover the devices to send file transfer requests to
            // The Sender used in RQS::discovery()
            let (tx, rx) = async_channel::bounded(1);
            let handle = tokio_runtime().spawn(clone!(
                #[weak(rename_to = mdns_discovery_broadcast_tx)]
                imp.mdns_discovery_broadcast_tx,
                async move {
                    let mdns_discovery_broadcast_tx = mdns_discovery_broadcast_tx
                        .lock()
                        .await
                        .as_ref()
                        .unwrap()
                        .clone();
                    let mut mdns_discovery_rx = mdns_discovery_broadcast_tx.subscribe();

                    loop {
                        match mdns_discovery_rx.recv().await {
                            Ok(endpoint_info) => {
                                tracing::trace!(?endpoint_info, "Processing endpoint");
                                tx.send(endpoint_info).await.unwrap();
                            }
                            Err(err) => {
                                tracing::error!(
                                    err = format!("{err:#}"),
                                    "mDNS discovery receiver"
                                );
                            }
                        }
                    }
                }
            ));
            imp.looping_async_tasks
                .borrow_mut()
                .push(LoopingTaskHandle::Tokio(handle));

            let handle = glib::spawn_future_local(clone!(
                #[weak]
                imp,
                async move {
                    loop {
                        {
                            let endpoint_info = rx.recv().await.unwrap();
                            // The phone on Packet's own Wi-Fi ("Make it
                            // faster"): not another device.
                            if imp.obj().faster_on_endpoint(&endpoint_info) {
                                continue;
                            }
                            imp.obj()
                                .update_nearby(objects::EndpointInfo(endpoint_info.clone()));
                            if endpoint_info.present.is_some() {
                                imp.obj().phone_seen_again(&endpoint_info.id);
                            }

                            let mut send_transfers_id_cache_guard =
                                imp.send_transfers_id_cache.lock().await;
                            if let Some(data_transfer) =
                                send_transfers_id_cache_guard.get(&endpoint_info.id)
                            {
                                // Update endpoint
                                let endpoint_info = objects::EndpointInfo(endpoint_info);
                                tracing::info!(%endpoint_info, "Updated endpoint");
                                data_transfer.set_endpoint_info(endpoint_info);
                            } else {
                                // Set new endpoint
                                let endpoint_info = objects::EndpointInfo(endpoint_info);
                                tracing::info!(%endpoint_info, "Discovered endpoint");
                                let obj = SendRequestState::new();
                                let id = endpoint_info.id.clone();
                                obj.set_endpoint_info(endpoint_info);
                                imp.recipient_model.insert(0, &obj);
                                send_transfers_id_cache_guard.insert(id, obj);
                            }
                        }
                    }
                }
            ));
            imp.looping_async_tasks
                .borrow_mut()
                .push(LoopingTaskHandle::Glib(handle));

            let handle = tokio_runtime().spawn(clone!(
                #[weak(rename_to = rqs)]
                imp.rqs,
                async move {
                    let mut visibility_receiver = rqs
                        .lock()
                        .await
                        .as_ref()
                        .expect("State must be set")
                        .visibility_sender
                        .lock()
                        .unwrap()
                        .subscribe();

                    loop {
                        match visibility_receiver.changed().await {
                            Ok(_) => {
                                // FIXME: Update visibility in UI, not used for now
                                // since visibility is not being set from outside
                                let visibility = visibility_receiver.borrow_and_update();
                                tracing::debug!(?visibility, "Visibility change");
                            }
                            Err(err) => {
                                tracing::error!(
                                    err = format!("{err:#}"),
                                    "Visibility watcher receiver"
                                );
                            }
                        }
                    }
                }
            ));
            imp.looping_async_tasks
                .borrow_mut()
                .push(LoopingTaskHandle::Tokio(handle));

            // A task that handles BLE advertisements from other nearby devices
            //
            // Close previous tasks and restart service whenever running RQS::run,
            // since that resets the ble receiver and other stuff, and here the
            // ble receiver is set to whichever one is in the Window state at the
            // time of setting up the task.
            let handle = tokio_runtime().spawn(clone!(
                #[weak(rename_to = ble_receiver)]
                imp.ble_receiver,
                async move {
                    let mut ble_receiver =
                        ble_receiver.lock().await.as_ref().unwrap().resubscribe();

                    // let mut last_sent = std::time::Instant::now() - std::time::Duration::from_secs(120);
                    loop {
                        match ble_receiver.recv().await {
                            Ok(_) => {
                                // let is_visible = device_visibility_switch.is_active();

                                // FIXME: The task is for the "A nearby device is sharing" feature
                                // where you're given an option to make yourself temporarily visible

                                // tracing::debug!("Received BLE event, show a \"A nearby device is sharing\" notification here")
                            }
                            Err(err) => {
                                tracing::error!(
                                    err = format!("{err:#}"),
                                    "Couldn't receive BLE event"
                                );
                            }
                        }
                    }
                }
            ));
            imp.looping_async_tasks
                .borrow_mut()
                .push(LoopingTaskHandle::Tokio(handle));
        }

        rqs_init_handle
    }
}

/// Starts Packet at login (hidden, in the background) through an entry in
/// ~/.config/autostart, or removes it.
fn set_autostart(enable: bool) -> anyhow::Result<()> {
    // The sandbox points XDG_CONFIG_HOME elsewhere: use the real one.
    let dir = glib::home_dir().join(".config").join("autostart");
    let file = dir.join(format!("{APP_ID}.desktop"));
    if !enable {
        if file.exists() {
            std::fs::remove_file(&file)?;
        }
        return Ok(());
    }
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        &file,
        format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=Packet\n\
             Comment=Quick Share: receive files from devices nearby\n\
             Exec=flatpak run --command=packet {APP_ID} --background\n\
             Icon={APP_ID}\n\
             X-Flatpak={APP_ID}\n\
             X-GNOME-Autostart-enabled=true\n\
             NoDisplay=true\n"
        ),
    )?;
    Ok(())
}

/// "5 GHz" and the like, from a Wi-Fi frequency in MHz.
fn wifi_band(mhz: i32) -> String {
    if mhz >= 5925 {
        gettext("6 GHz")
    } else if mhz >= 4900 {
        gettext("5 GHz")
    } else {
        gettext("2.4 GHz")
    }
}

/// Running on the COSMIC desktop (where the Packet panel applet lives).
fn on_cosmic() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_uppercase().contains("COSMIC"))
}

/// What a send that is still reaching the phone is doing, in words.
pub fn connecting_text() -> String {
    let Some((elapsed, need_address)) = rqs_lib::hdl::ble_gatt::connect_status() else {
        return gettext("Reaching the phone…");
    };
    let secs = elapsed.as_secs();
    if need_address {
        formatx!(
            gettext("Phone changed its Bluetooth address, finding it again · {} s"),
            secs
        )
        .unwrap_or_default()
    } else if secs < 8 {
        gettext("Opening a Bluetooth link to the phone…")
    } else {
        formatx!(
            gettext("Still reaching the phone · keep it unlocked and close · {} s"),
            secs
        )
        .unwrap_or_default()
    }
}
