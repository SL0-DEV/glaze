using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Reflection;
using System.Threading.Tasks;
using System.Windows.Forms;

namespace Glaze {
    internal sealed class SetupWindow : Form {
        public bool BackgroundNotice { get; set; }
        protected override bool ShowWithoutActivation { get { return BackgroundNotice; } }

        internal static readonly string VersionName = Assembly.GetExecutingAssembly().GetName().Version.ToString(3);
        readonly Label title = new Label(), description = new Label(), status = new Label();
        readonly Button action = new Button(), cancel = new Button();
        readonly ProgressBar progress = new ProgressBar();
        bool busy;
        Func<Task> next;

        public SetupWindow() {
            AutoScaleDimensions = new SizeF(96, 96);
            AutoScaleMode = AutoScaleMode.Dpi;
            ClientSize = new Size(510, 344);
            StartPosition = FormStartPosition.CenterScreen;
            FormBorderStyle = FormBorderStyle.FixedSingle;
            MaximizeBox = false;
            BackColor = Color.FromArgb(24, 25, 29);
            ForeColor = Color.White;
            Font = new Font("Segoe UI", 10);
            Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath);
            Controls.Add(new PictureBox { Image = Icon.ToBitmap(), SizeMode = PictureBoxSizeMode.Zoom, Bounds = new Rectangle(32, 27, 36, 36) });
            AddLabel(new Label { Text = "Glaze", Font = new Font("Segoe UI Semibold", 14) }, 79, 31, 200, 30);
            AddLabel(new Label { Text = "Windows x64    /    " + VersionName, TextAlign = ContentAlignment.MiddleRight }, 250, 30, 226, 30);
            title.Font = new Font("Segoe UI Semibold", 18);
            AddLabel(title, 29, 85, 450, 42);
            AddLabel(description, 31, 133, 448, 74);
            description.ForeColor = Color.FromArgb(207, 211, 222);
            AddLabel(status, 31, 210, 448, 45);
            status.ForeColor = Color.FromArgb(169, 185, 216);
            progress.Bounds = new Rectangle(34, 257, 442, 5);
            progress.Style = ProgressBarStyle.Marquee;
            progress.Visible = false;
            Controls.Add(progress);
            AddButton(cancel, 191, 123, Color.FromArgb(54, 56, 64), Color.White);
            AddButton(action, 324, 152, Color.FromArgb(192, 212, 255), Color.FromArgb(19, 30, 54));
            cancel.Text = "Cancel";
            cancel.Click += delegate { Close(); };
            CancelButton = cancel;
            FormClosing += (s, e) => { if (busy && e.CloseReason == CloseReason.UserClosing) e.Cancel = true; };
            action.Click += async delegate {
                if (next == null) { Close(); return; }
                Busy(true);
                try { await next(); }
                catch (Exception ex) {
                    Busy(false);
                    MessageBox.Show(this, ex.Message, Text, MessageBoxButtons.OK, MessageBoxIcon.Error);
                    status.Text = "Please check the message and try again.";
                }
            };
        }

        void AddLabel(Label l, int x, int y, int width, int height) {
            l.Bounds = new Rectangle(x, y, width, height);
            Controls.Add(l);
        }
        void AddButton(Button b, int x, int width, Color bg, Color fg) {
            b.Bounds = new Rectangle(x, 279, width, 38);
            b.FlatStyle = FlatStyle.Flat;
            b.FlatAppearance.BorderSize = 0;
            b.BackColor = bg;
            b.ForeColor = fg;
            Controls.Add(b);
        }
        void Busy(bool value) {
            busy = value;
            progress.Visible = value;
            action.Enabled = cancel.Enabled = !value;
        }
        public void Stage(string heading, string body, string detail, string button, Func<Task> onClick) {
            Busy(false);
            next = onClick;
            title.Text = heading;
            description.Text = body;
            status.Text = detail;
            action.Text = button;
            cancel.Visible = onClick != null;
            AcceptButton = onClick == null ? action : null;
        }
        public void Report(string message) { status.Text = message; }

        [STAThread]
        static int Main(string[] args) {
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            try {
                using (var window = new SetupWindow()) {
#if UPDATER
                    return Updates.Run(window, args);
#else
                    return Installer.Run(window);
#endif
                }
            } catch (Exception e) {
                if (Array.IndexOf(args, "--background") < 0)
                    MessageBox.Show(e.Message, "Glaze", MessageBoxButtons.OK, MessageBoxIcon.Error);
                return 1;
            }
        }
    }
}
