using System;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Security.Principal;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Threading;

namespace Glaze {
    internal static class Installer {
        internal static string Extract(string work) {
            using (var data = Assembly.GetExecutingAssembly().GetManifestResourceStream("Glaze.pack"))
            using (var zip = new ZipArchive(new MemoryStream(Pack.Read(data)), ZipArchiveMode.Read)) {
                zip.ExtractToDirectory(work);
            }
            return Path.Combine(work, "Glaze-" + SetupWindow.VersionName + "-windows-x64");
        }

        static void Install(string root, Action<string> said) { Script(root, "install.ps1", "", said); }

        /// Runs one of Glaze's own scripts. `said` gets its lines as they come.
        static void Script(string root, string name, string options, Action<string> said) {
            var shell = Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe");
            // Only the message reaches the person, without PowerShell's position and category lines.
            var info = new ProcessStartInfo(shell, "-NoProfile -NonInteractive -ExecutionPolicy Bypass -Command \"try { & '" +
                Path.Combine(root, name).Replace("'", "''") +
                "'" + options + "; exit 0 } catch { [Console]::Error.WriteLine($_.Exception.Message); exit 1 }\"") {
                UseShellExecute = false, CreateNoWindow = true, WorkingDirectory = root,
                RedirectStandardError = true, RedirectStandardOutput = true
            };
            info.EnvironmentVariables["GLAZE_SETUP_STEPS"] = "1"; // Write-Step in release-common.ps1
            using (var child = Process.Start(info)) {
                var output = new StringBuilder();
                child.OutputDataReceived += (s, e) => {
                    if (e.Data == null) return;
                    if (said != null && e.Data.StartsWith("@@ ")) said(e.Data);
                    else output.AppendLine(e.Data);
                };
                child.BeginOutputReadLine();
                string error = child.StandardError.ReadToEnd().Trim();
                child.WaitForExit();
                if (child.ExitCode == 0) return;
                if (error.Length == 0) error = output.ToString().Trim();
                if (error.Length > 600) error = error.Substring(0, 600) + "...";
                throw new InvalidOperationException(error);
            }
        }

        /// The version that is installed, or null.
        static string Installed(string folder) {
            string state = Path.Combine(folder, "glaze-install.json");
            if (!File.Exists(state)) return null;
            var version = Regex.Match(File.ReadAllText(state), "\"version\":\\s*\"([0-9.]+)\"");
            return version.Success ? version.Groups[1].Value : "";
        }

        const string Title = "Glaze Setup";
        public static int Run(string[] args) {
            // One at a time: started again, it shows the one that is open.
            if (SetupWindow.Front(Title)) return 0;
            if (new WindowsPrincipal(WindowsIdentity.GetCurrent()).IsInRole(WindowsBuiltInRole.Administrator))
                throw new SetupException("Start Setup without administrator rights", "Glaze is installed for your own account. Open Setup with a double click instead.");
            string folder = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Programs", "Glaze");
            string installed = Installed(folder);
            var window = new SetupWindow(Title, false, installed == null);
            // The updater already asked, and its card was here with the bar this far.
            bool asked = installed != null && Array.IndexOf(args, "--update") >= 0;
            int at = Array.IndexOf(args, "--at");
            if (asked && at >= 0 && at + 1 < args.Length) {
                var place = args[at + 1].Split(',');
                double x, y, share;
                if (place.Length == 3 && Number(place[0], out x) && Number(place[1], out y) && Number(place[2], out share) && share >= 0 && share < 1) {
                    window.At(new Point(x, y));
                    window.From(share);
                }
            }
            if (asked) {
                Updating(window, installed);
                window.Loaded += delegate { window.Again(() => Start(window, folder)); };
            } else Welcome(window, folder);
            window.Loaded += delegate { Task.Run(() => Tidy(Path.GetTempPath(), DateTime.UtcNow)); };
            // What is unpacked goes here at the latest: a step's own end isn't reached once the window has
            // closed. A trial that Windows ends by signing out keeps its files, for the next sign-in to end it.
            try { window.Open(); }
            finally { if (unpacked != null && !trying) Delete(unpacked); }
            return 0;
        }
        static bool Number(string text, out double value) { return double.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out value); }

        static void Welcome(SetupWindow window, string folder) {
            string installed = Installed(folder);
            Func<Task> start = () => Start(window, folder);
            if (installed == null) {
                window.Stage("Your desktop, the way you like it",
                    "A bar, a dock, widgets and apps that belong together, light on your PC. Glaze is for your Windows account only and starts when you sign in.",
                    "Install", start);
                window.Offer("Try it first", () => Try(window, folder));
            } else {
                window.Stage(installed == SetupWindow.VersionName ? "Install Glaze " + installed + " again" : "Update to Glaze " + SetupWindow.VersionName,
                    (installed == SetupWindow.VersionName ? "" : "You have " + installed + ". ") + "Your settings stay as they are, and it takes less than a minute.",
                    installed == SetupWindow.VersionName ? "Install" : "Update", start);
            }
        }

        static void Updating(SetupWindow window, string installed) {
            if (installed == null) window.Working("Installing Glaze", "Studio opens when it's ready, so that you can choose your desktop.", null);
            else window.Working("Updating Glaze", (installed == SetupWindow.VersionName ? "" : "From " + installed + " to " + SetupWindow.VersionName + ". ") +
                "At the end the bars go away for a few seconds.", null);
        }

        static async Task Start(SetupWindow window, string folder) {
            Updating(window, Installed(folder));
            var apps = new OpenApps(folder);
            string open = apps.Names();
            if (open.Length != 0) {
                window.Step(0, "Closing " + open);
                open = await Task.Run(() => apps.Close(4000));
                if (open.Length != 0) { Wait(window, folder, apps, open); return; }
            }
            await Unpack(window, folder);
        }

        /// An app asks about unsaved work or is still copying. The update goes on by itself once it
        /// is closed.
        static void Wait(SetupWindow window, string folder, OpenApps apps, string open) {
            var clock = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(500) };
            Action next = delegate {
                clock.Stop();
                window.Again(delegate { Updating(window, Installed(folder)); return Unpack(window, folder); });
            };
            bool many = open.Contains(" and ");
            window.Stage(open + (many ? " are" : " is") + " still open",
                (many ? "They may have" : "It may have") + " something to save or files to finish copying. Once " +
                (many ? "they are" : "it is") + " closed, the update goes on by itself.",
                "Show " + (many ? "them" : "it"), delegate {
                    clock.Stop();
                    string left = apps.Names();
                    if (left.Length == 0) next();
                    else Wait(window, folder, apps, left);
                    return Task.FromResult(0);
                });
            // Loses what isn't saved.
            window.Offer("Close anyway", async delegate {
                clock.Stop();
                string left = await Task.Run(() => apps.End());
                if (left.Length == 0) { next(); return; }
                clock.Start();
                throw new SetupException("Close " + left + " yourself", "Windows doesn't let Setup do it, because it runs as administrator. " +
                    "Once it is closed, the update goes on by itself.");
            });
            clock.Tick += delegate { if (apps.Ask().Length == 0) next(); };
            window.Closed += delegate { clock.Stop(); };
            clock.Start();
            // The app's own question is in the middle of its window.
            window.Aside();
            apps.Show();
        }

        static async Task Unpack(SetupWindow window, string folder) {
            string work = WorkFolder();
            // The bar goes from where it is now to its end; the updater has used some of it.
            double from = window.Shown;
            window.Step(from, "Unpacking", from + (1 - from) * 0.12, 1500);
            try { await Finish(window, folder, await Task.Run(() => Extract(work)), from); }
            finally { Delete(work); }
        }

        static async Task Finish(SetupWindow window, string folder, string root, double from) {
            string installed = Installed(folder);
            try {
                await Task.Run(() => Install(root, line => {
                    // "@@ from to milliseconds text", in hundredths of the whole.
                    var part = line.Split(new[] { ' ' }, 5);
                    double at, until;
                    int time;
                    if (part.Length == 5 && Number(part[1], out at) && Number(part[2], out until) && int.TryParse(part[3], out time))
                        window.Step(from + (1 - from) * at / 100, part[4], from + (1 - from) * until / 100, time);
                }));
            } catch (InvalidOperationException e) {
                string message = e.Message;
                if (installed != null && !message.Contains("roll back")) message += "\nNothing was changed: you still have " + installed + ".";
                throw new SetupException(installed == null ? "Glaze isn't installed yet" : "The update didn't finish", message);
            }
            window.Working("Glaze " + SetupWindow.VersionName + " is ready", installed == null ? "Studio opens now." : "Everything is where you left it.", null);
            window.Step(1, "Done");
            await Task.Delay(1400);
            window.Leave();
        }

        static string unpacked;
        static bool trying;
        static string WorkFolder() {
            return unpacked = Path.Combine(Path.GetTempPath(), "GlazeSetup-" + Guid.NewGuid().ToString("N"));
        }

        /// Deletes what a Setup that was interrupted left there more than a day ago.
        internal static void Tidy(string temp, DateTime now) {
            foreach (string left in Directory.GetDirectories(temp, "GlazeSetup-*")) {
                Guid id;
                if (!File.Exists(Path.Combine(left, "trial.json")) && Guid.TryParseExact(Path.GetFileName(left).Substring(11), "N", out id) && now - Directory.GetCreationTimeUtc(left) > TimeSpan.FromDays(1)) Delete(left);
            }
        }

        static void Delete(string work) {
            try { if (Directory.Exists(work)) Directory.Delete(work, true); }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
        }

        /// Runs Glaze from the unpacked folder for a while. try.ps1 starts it and puts everything back.
        static async Task Try(SetupWindow window, string folder) {
            string work = WorkFolder(), root;
            window.From(0);
            window.Working("Starting Glaze", "Nothing is installed: Glaze runs from a temporary folder.", null);
            try {
                window.Step(0, "Unpacking", 0.4, 1500);
                root = await Task.Run(() => Extract(work));
                window.Step(0.4, "Starting", 0.95, 4000);
                trying = true;
                await Task.Run(() => Script(root, "try.ps1", "", null));
            } catch { trying = false; Delete(work); throw; }

            var end = DateTime.UtcNow.AddMinutes(15);
            var clock = new DispatcherTimer { Interval = TimeSpan.FromSeconds(1) };
            Func<string, Task> close = async options => {
                clock.Stop();
                window.From(0);
                window.Working("Putting your desktop back", "It will be as it was before.", null);
                window.Step(0, "Closing Glaze", 0.95, 6000);
                string left = await Task.Run(() => new OpenApps(Path.Combine(root, "payload")).Close(10000));
                if (left.Length != 0)
                    throw new SetupException(left + (left.Contains(" and ") ? " are" : " is") + " still open", "Something may not be saved yet. Finish there and close it, then try again.");
                await Task.Run(() => Script(root, "try.ps1", options, null));
                trying = false;
            };
            Func<Task> stop = async delegate {
                await close(" -End");
                window.Stage("Your desktop is back", "Glaze is closed, and this PC is as it was before.", "Install", () => Start(window, folder));
                window.Offer("Try it again", () => Try(window, folder));
                window.BeforeClosing("Close", null);
            };
            window.Aside();
            window.Stage("You are trying Glaze", "Stop brings your desktop back as it was and deletes what you made here. Keep installs Glaze with all of it.",
                "Keep Glaze", async delegate {
                    await close(" -End -Keep");
                    window.From(0);
                    window.Working("Installing Glaze", "With everything you set up.", null);
                    await Finish(window, folder, root, 0);
                    Delete(work);
                });
            window.BeforeClosing("Stop", stop);
            EventHandler tick = delegate {
                var left = end - DateTime.UtcNow;
                if (left > TimeSpan.Zero) { window.Report(string.Format("{0}:{1:00} left", (int)left.TotalMinutes, left.Seconds)); return; }
                clock.Stop();
                window.Begin(stop);
            };
            clock.Tick += tick;
            tick(null, null);
            clock.Start();
        }
    }
}
