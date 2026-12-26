using System;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Imaging;
using System.Windows.Shell;
using Microsoft.Win32;

namespace Glaze {
    /// What went wrong, with a heading of its own. The message says what the person can do.
    internal sealed class SetupException : Exception {
        public readonly string Heading;
        public SetupException(string heading, string message) : base(message) { Heading = heading; }
    }

    /// The one window of Setup and of the updater: a small card that asks, shows how far it is, and
    /// says what went wrong, all in the same place. Setup's first run has a picture above it.
    internal sealed class SetupWindow : Window {
        const double Small = 440, Large = 560, Edge = 22;

        /// The person closed it, rather than Windows ending the session.
        public bool Dismissed { get; private set; }
        internal static readonly string VersionName = Assembly.GetExecutingAssembly().GetName().Version.ToString(3);

        readonly TextBlock heading, body, doing, share, note, link;
        readonly FrameworkElement work, choices, words;
        readonly Border bar;
        readonly Button action, cancel, other, close;
        readonly Image picture;
        readonly bool notice;
        bool busy, ending, leaving;
        Func<Task> next, instead, closing;
        Action stop;
        double shown;

        /// `quiet` is a notice: where notifications are, and without taking the keyboard.
        public SetupWindow(string title, bool quiet, bool large) {
            notice = quiet;
            Title = title;
            Width = large ? Large : Small;
            SizeToContent = SizeToContent.Height;
            ResizeMode = ResizeMode.CanMinimize;
            WindowStartupLocation = WindowStartupLocation.CenterScreen;
            ShowActivated = !quiet;
            // Windows ignores a program that asks for this later without being in front, and what
            // started this one (the updater, the tray menu) has given its place away by now: the
            // window would open behind a browser.
            Topmost = true;
            // Glass all over gives a window without a caption its shadow and its open animation.
            WindowChrome.SetWindowChrome(this, new WindowChrome {
                CaptionHeight = 0, ResizeBorderThickness = new Thickness(0), GlassFrameThickness = new Thickness(-1), UseAeroCaptionButtons = false
            });
            FontFamily = new FontFamily("Segoe UI Variable Text, Segoe UI");
            Icon = Resource("logo.png");

            var root = (Grid)XamlReader.Parse(Look.Fill(Text("Window.xaml")));
            Content = root;
            heading = (TextBlock)root.FindName("Heading"); body = (TextBlock)root.FindName("Body");
            doing = (TextBlock)root.FindName("Doing"); share = (TextBlock)root.FindName("Share");
            note = (TextBlock)root.FindName("Note"); link = (TextBlock)root.FindName("Link");
            work = (FrameworkElement)root.FindName("Work"); choices = (FrameworkElement)root.FindName("Choices");
            words = (FrameworkElement)root.FindName("Words");
            bar = (Border)root.FindName("Bar");
            action = (Button)root.FindName("Action"); cancel = (Button)root.FindName("Cancel");
            other = (Button)root.FindName("Other"); close = (Button)root.FindName("Close");
            ((Image)root.FindName("Logo")).Source = Icon;
            picture = (Image)root.FindName("Picture");
            if (large) {
                picture.Source = Resource("desktop.jpg");
                picture.Height = Large * 9 / 16;
                picture.Visibility = Visibility.Visible;
                closeInk = close.Foreground;
                close.Foreground = Brushes.White;
            }

            cancel.Click += delegate { Close(); };
            close.Click += delegate { if (stop != null) stop(); else Close(); };
            action.Click += delegate { if (next == null) Close(); else Begin(next); };
            other.Click += delegate { Begin(instead); };
            MouseLeftButtonDown += delegate { DragMove(); };
            PreviewKeyDown += (s, e) => {
                if (e.Key == Key.Tab) action.Tag = cancel.Tag = other.Tag = "keys";
                if (e.Key != Key.Escape) return;
                if (stop != null) stop(); else Close();
            };
            SizeChanged += (s, e) => { if (notice && IsLoaded) Top -= e.NewSize.Height - e.PreviousSize.Height; };
        }

        static Stream Data(string name) { return Assembly.GetExecutingAssembly().GetManifestResourceStream(name); }
        static string Text(string name) { using (var reader = new StreamReader(Data(name))) return reader.ReadToEnd(); }
        static BitmapSource Resource(string name) {
            using (var data = Data(name)) return BitmapFrame.Create(data, BitmapCreateOptions.None, BitmapCacheOption.OnLoad);
        }

        /// Where the updater's card was, so that Setup's takes its place.
        public void At(Point place) {
            WindowStartupLocation = WindowStartupLocation.Manual;
            var area = SystemParameters.WorkArea;
            Left = Math.Max(area.Left, Math.Min(place.X, area.Right - Width));
            Top = Math.Max(area.Top, Math.Min(place.Y, area.Bottom - 170));
        }

        /// The small card, out of the way: there is something else to look at now.
        public void Aside() {
            if (closeInk != null) close.Foreground = closeInk;
            picture.Visibility = Visibility.Collapsed;
            body.MinHeight = 0;
            Width = Small;
            UpdateLayout();
            Corner();
        }
        Brush closeInk;
        void Corner() {
            var area = SystemParameters.WorkArea;
            WindowStartupLocation = WindowStartupLocation.Manual;
            Left = area.Right - ActualWidth - 16;
            Top = area.Bottom - ActualHeight - 16;
        }

        protected override void OnSourceInitialized(EventArgs e) {
            base.OnSourceInitialized(e);
            var handle = new WindowInteropHelper(this).Handle;
            // Software: a card this small needs no graphics driver in its process.
            HwndSource.FromHwnd(handle).CompositionTarget.RenderMode = RenderMode.SoftwareOnly;
            Set(handle, 20 /* DWMWA_USE_IMMERSIVE_DARK_MODE */, Look.Dark ? 1 : 0);
            Set(handle, 33 /* DWMWA_WINDOW_CORNER_PREFERENCE */, 2 /* round */);
            // Not in the middle of what the person is doing.
            if (notice) Corner();
        }
        protected override void OnContentRendered(EventArgs e) {
            base.OnContentRendered(e);
            // Open in front, and from here on a window like any other.
            if (!notice) SetWindowPos(new WindowInteropHelper(this).Handle, (IntPtr)(-2) /* HWND_NOTOPMOST */, 0, 0, 0, 0, 0x13 /* no size, move, activation */);
        }
        static void Set(IntPtr window, int what, int value) { DwmSetWindowAttribute(window, what, ref value, 4); }
        [DllImport("dwmapi.dll")] static extern int DwmSetWindowAttribute(IntPtr window, int what, ref int value, int size);
        [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);

        /// Brings the window with this title to the front, if there is one.
        public static bool Front(string title) {
            IntPtr open = FindWindow(null, title);
            if (open == IntPtr.Zero) return false;
            ShowWindow(open, 9 /* SW_RESTORE */);
            SetForegroundWindow(open);
            return true;
        }
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindow(string type, string title);
        [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr window, int command);
        [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr window);

        protected override void OnClosing(CancelEventArgs e) {
            base.OnClosing(e);
            if (ending || leaving) return;
            e.Cancel = busy || closing != null;
            Dismissed = !e.Cancel;
            if (closing != null) Begin(closing);
        }
        /// Closes it because the work is done.
        public void Leave() { leaving = true; Close(); }

        /// Goes on with this step by itself, also from inside another one.
        public void Again(Func<Task> step) { busy = false; Begin(step); }

        /// Runs one step, unless another is under way, and shows what went wrong.
        public async void Begin(Func<Task> step) {
            if (busy) return;
            busy = true;
            try { await step(); }
            catch (OperationCanceledException) { busy = false; }
            catch (Exception ex) {
                var known = ex as SetupException;
                Stage(known != null ? known.Heading : "That didn't work", ex.Message, "Try again", delegate { return step(); }, true);
            }
            busy = false;
        }

        /// Asks: a heading, what it means, and the button that goes on. Without a step the button closes the window.
        public void Stage(string title, string text, string button, Func<Task> onClick) { Stage(title, text, button, onClick, false); }

        void Stage(string title, string text, string button, Func<Task> onClick, bool failed) {
            busy = false;
            next = onClick;
            stop = null;
            Say(title, text);
            note.Text = "";
            action.Content = button;
            // The X closes the window; `BeforeClosing` adds a button where that has a name.
            cancel.Visibility = other.Visibility = link.Visibility = Visibility.Collapsed;
            // What has to happen before the window closes still has to when it failed once.
            if (!failed) closing = null;
            close.Visibility = Visibility.Visible;
            work.Visibility = Visibility.Hidden;
            choices.Visibility = Visibility.Visible;
            Fade(choices);
            action.IsDefault = true;
        }

        /// Shows that something is under way. `cancelled` runs when the person closes the window; without it they can't.
        public void Working(string title, string text, Action cancelled) {
            busy = true;
            stop = cancelled;
            Say(title, text);
            close.Visibility = cancelled != null ? Visibility.Visible : Visibility.Collapsed;
            choices.Visibility = Visibility.Hidden;
            if (work.Visibility != Visibility.Visible) Fade(work);
            work.Visibility = Visibility.Visible;
        }

        // The bar isn't on the taskbar button too: without Explorer, WPF's part for that throws.
        /// How far the work is, from 0 to 1, and what it does now. It moves on towards `until` for about this long.
        public void Step(double at, string text, double until = 0, int milliseconds = 0) {
            if (!Dispatcher.CheckAccess()) { Dispatcher.BeginInvoke(new Action(() => Step(at, text, until, milliseconds))); return; }
            doing.Text = text;
            // Never back: a step that took longer than usual was shown further on already.
            at = Math.Max(at, shown);
            until = Math.Max(at, until);
            var way = new DoubleAnimationUsingKeyFrames();
            var quick = SystemParameters.ClientAreaAnimation ? 260 : 0;
            way.KeyFrames.Add(new EasingDoubleKeyFrame(at, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(quick)), new CubicEase { EasingMode = EasingMode.EaseOut }));
            if (until > at) way.KeyFrames.Add(new EasingDoubleKeyFrame(until, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(quick + milliseconds)), new QuadraticEase { EasingMode = EasingMode.EaseOut }));
            BeginAnimation(ShareProperty, way);
        }
        static readonly DependencyProperty ShareProperty = DependencyProperty.Register("Share", typeof(double), typeof(SetupWindow),
            new PropertyMetadata(0.0, (window, change) => ((SetupWindow)window).Show((double)change.NewValue)));
        void Show(double value) {
            shown = value;
            bar.Width = value <= 0 ? 0 : Math.Max(6, value * (Width - 2 * Edge));
            share.Text = Counts ? (int)(value * 100) + " %" : "";
        }
        /// A new piece of work starts its bar from here.
        public void From(double value) { BeginAnimation(ShareProperty, null); Show(value); }
        public double Shown { get { return shown; } }
        /// Off while nobody knows how long it takes.
        public bool Counts = true;

        void Say(string title, string text) {
            if (heading.Text == title && body.Text == text) return;
            // The card may grow, and stays as it is when there is less to say.
            body.MinHeight = body.ActualHeight;
            heading.Text = title;
            body.Text = text;
            Fade(words);
        }
        void Fade(FrameworkElement what) {
            if (IsLoaded && SystemParameters.ClientAreaAnimation) what.BeginAnimation(OpacityProperty, new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(180)));
        }

        /// One more choice at this stage.
        public void Offer(string button, Func<Task> onClick) {
            instead = onClick;
            other.Content = button;
            other.Visibility = Visibility.Visible;
        }
        /// A page to read, at the left of the buttons.
        public void Page(string text, string address) {
            if (page == null) link.MouseLeftButtonDown += (s, e) => { e.Handled = true; Process.Start(page); };
            page = address;
            link.Text = text;
            link.Visibility = Visibility.Visible;
        }
        string page;
        /// The name of the button that closes the window, and what has to happen first, if anything.
        public void BeforeClosing(string button, Func<Task> step) {
            closing = step;
            cancel.Content = button;
            cancel.Visibility = Visibility.Visible;
        }
        /// A word beside the buttons.
        public void Report(string message) { note.Text = message; }

        /// Shows it until it is closed.
        public void Open() {
            var application = Application.Current ?? new Application();
            application.SessionEnding += delegate { ending = true; };
            application.Run(this);
        }

        [STAThread]
        static int Main(string[] args) {
            try {
#if UPDATER
                return Updates.Run(args);
#else
                return Installer.Run(args);
#endif
            } catch (Exception e) {
                if (Array.IndexOf(args, "--background") >= 0) return 1;
                var known = e as SetupException;
                var window = new SetupWindow("Glaze", false, false);
                window.Stage(known != null ? known.Heading : "That didn't work", e.Message, "Close", null);
                window.Open();
                return 1;
            }
        }
    }

    /// Windows' own colours: light or dark as its apps are, with the person's accent.
    internal static class Look {
        public static readonly bool Dark = Read(@"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "AppsUseLightTheme", 1) == 0;

        static int Read(string key, string name, int otherwise) {
            using (var at = Registry.CurrentUser.OpenSubKey(key)) {
                var value = at == null ? null : at.GetValue(name);
                return value is int ? (int)value : otherwise;
            }
        }
        static double Light(Color c) { return (0.299 * c.R + 0.587 * c.G + 0.114 * c.B) / 255; }
        static Color Mix(Color a, Color b, double share) {
            return Color.FromRgb((byte)(a.R + (b.R - a.R) * share), (byte)(a.G + (b.G - a.G) * share), (byte)(a.B + (b.B - a.B) * share));
        }

        public static string Fill(string xaml) {
            int saved = Read(@"Software\Microsoft\Windows\DWM", "AccentColor", unchecked((int)0xFFD47800)); // ABGR
            var accent = Color.FromRgb((byte)saved, (byte)(saved >> 8), (byte)(saved >> 16));
            var paper = Dark ? Color.FromRgb(0x20, 0x20, 0x22) : Color.FromRgb(0xFB, 0xFB, 0xFC);
            // An accent close to the card's own colour would hide the button and the bar.
            if (Math.Abs(Light(accent) - Light(paper)) < 0.18) accent = Mix(accent, Dark ? Colors.White : Colors.Black, 0.45);
            var link = Dark ? Mix(accent, Colors.White, 0.4) : Mix(accent, Colors.Black, 0.15);
            return xaml.Replace("{paper}", paper.ToString()).Replace("{ink}", Dark ? "#FFF4F4F6" : "#FF17171A")
                .Replace("{soft}", Dark ? "#B4EBEBF5" : "#C83C3C43").Replace("{fill}", Dark ? "#24FFFFFF" : "#14000000")
                .Replace("{accent}", accent.ToString()).Replace("{onaccent}", Light(accent) > 0.62 ? "#FF111113" : "#FFFFFFFF")
                .Replace("{link}", link.ToString());
        }
    }
}
