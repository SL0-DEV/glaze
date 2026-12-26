using System;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Net.Http;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Web.Script.Serialization;

namespace Glaze {
    internal static class Updates {
        const string Feed = "https://api.github.com/repos/Snowy7/glaze/releases?per_page=30";
        const string Downloads = "https://github.com/Snowy7/glaze/releases/download/v";
        const long MaxSetupBytes = 256L * 1024 * 1024;

        public sealed class Release {
            public string tag_name { get; set; }
            public bool draft { get; set; }
            public bool prerelease { get; set; }
            public Asset[] assets { get; set; }
        }
        public sealed class Asset {
            public string name { get; set; }
            public string state { get; set; }
            public long size { get; set; }
        }
        static string Filename(Version v) { return "GlazeSetup-" + v + "-x64.exe"; }

        // Published pre-releases are the distribution channel for 0.x builds.
        internal static Version Latest(string json, Version installed) {
            var releases = new JavaScriptSerializer().Deserialize<Release[]>(json);
            if (releases == null) return installed;
            Version newest = installed;
            foreach (var release in releases) {
                Version v;
                if (release == null || release.draft || release.assets == null || string.IsNullOrEmpty(release.tag_name)
                    || release.tag_name[0] != 'v' || !Version.TryParse(release.tag_name.Substring(1), out v)
                    || v.Build < 0 || v.Revision >= 0 || "v" + v != release.tag_name || v <= newest
                    || (installed.Major != 0 && release.prerelease)) continue;
                string name = Filename(v);
                bool setup = false, signature = false;
                foreach (Asset a in release.assets) {
                    if (a == null || a.state != "uploaded" || a.size <= 0) continue;
                    if (a.name == name && a.size <= MaxSetupBytes) setup = true;
                    if (a.name == name + ".sig" && a.size <= 2048) signature = true;
                }
                if (setup && signature) newest = v;
            }
            return newest;
        }

        // The trusted public certificate ships in the installed helper, never in the feed.
        internal static bool Verify(Stream file, Version v, byte[] signature) {
            if (file == null || v == null || signature == null || signature.Length == 0) return false;
            using (var data = Assembly.GetExecutingAssembly().GetManifestResourceStream("publisher.cer")) {
                if (data == null) return false;
                using (var reader = new BinaryReader(data))
                using (var cert = new X509Certificate2(reader.ReadBytes((int)data.Length)))
                using (var key = cert.GetRSAPublicKey())
                using (var sha = SHA256.Create()) {
                    string hash = BitConverter.ToString(sha.ComputeHash(file)).Replace("-", "");
                    var message = Encoding.ASCII.GetBytes(Filename(v) + "\n" + hash);
                    return key.VerifyData(message, signature, HashAlgorithmName.SHA256, RSASignaturePadding.Pkcs1);
                }
            }
        }

        static HttpClient Client(long limit) {
            // The in-box compiler targets legacy Framework defaults. Use the OS
            // protocol policy for metadata and downloads, as on newer Frameworks.
            AppContext.SetSwitch("Switch.System.Net.DontEnableSystemDefaultTlsVersions", false);
            AppContext.SetSwitch("Switch.System.Net.DontEnableSchUseStrongCrypto", false);
            var client = new HttpClient { Timeout = TimeSpan.FromSeconds(20), MaxResponseContentBufferSize = limit };
            client.DefaultRequestHeaders.UserAgent.ParseAdd("Glaze/" + SetupWindow.VersionName);
            return client;
        }

        /// The bar's part for the download. Setup's card goes on from there.
        const double Downloaded = 0.45;

        static async Task Download(SetupWindow window, Version current, Version version) {
            string url = Downloads + version + "/" + Filename(version);
            string folder = Kept;
            Directory.CreateDirectory(folder);
            string setup = Path.Combine(folder, Filename(version));
            string partial = setup + "." + Guid.NewGuid().ToString("N") + ".part";
            bool cancelled = false;
            try {
                using (var client = Client(2048))
                using (var timeout = new CancellationTokenSource(TimeSpan.FromMinutes(10))) {
                    window.Counts = true;
                    window.From(0);
                    window.Working("Updating Glaze", "From " + current + " to " + version + ". You can keep working.",
                        delegate { cancelled = true; timeout.Cancel(); });
                    window.Step(0, "Asking GitHub", 0.03, 1500);
                    byte[] signature = await client.GetByteArrayAsync(url + ".sig");
                    using (var response = await client.GetAsync(url, HttpCompletionOption.ResponseHeadersRead, timeout.Token))
                    using (var input = await response.EnsureSuccessStatusCode().Content.ReadAsStreamAsync())
                    using (var output = new FileStream(partial, FileMode.CreateNew, FileAccess.ReadWrite, FileShare.None, 81920, true)) {
                        var buffer = new byte[81920];
                        int count;
                        long previous = 0, whole = (response.Content.Headers.ContentLength ?? 0) / 1048576;
                        while ((count = await input.ReadAsync(buffer, 0, buffer.Length, timeout.Token)) > 0) {
                            if (output.Length + count > MaxSetupBytes) throw new InvalidDataException("Setup download too large.");
                            await output.WriteAsync(buffer, 0, count, timeout.Token);
                            long mb = output.Length / 1048576;
                            if (mb != previous) window.Step(whole > 0 ? 0.03 + 0.38 * Math.Min(mb, whole) / whole : 0.03, "Downloading, " + mb + (whole > 0 ? " of " + whole : "") + " MB");
                            previous = mb;
                        }
                        window.Step(0.41, "Checking the download", Downloaded, 4000);
                        output.Position = 0;
                        if (!await Task.Run(() => Verify(output, version, signature)))
                            throw new SetupException("This download isn't right", "It isn't signed by Glaze, so it was not used. Nothing was changed: you still have " + current + ".");
                    }
                }
                if (File.Exists(setup)) File.Replace(partial, setup, null);
                else File.Move(partial, setup);
                string place = string.Format(CultureInfo.InvariantCulture, " --at {0:0},{1:0},{2}", window.Left, window.Top, Downloaded);
                using (var next = Process.Start(new ProcessStartInfo(setup, "--update" + place) { UseShellExecute = false, WorkingDirectory = folder })) {
                    started = true;
                    // Until Setup's window is there: closing now would hand the front to another program.
                    AllowSetForegroundWindow(next.Id);
                    await Task.Run(() => {
                        try { next.WaitForInputIdle(10000); }
                        catch (InvalidOperationException) { /* It has ended already. */ }
                    });
                }
                window.Leave();
            } catch (OperationCanceledException) {
                if (!cancelled) throw new SetupException("The download took too long", "Check your connection and try again. Nothing was changed.");
                Offer(window, current, version);
            } catch (HttpRequestException) {
                throw new SetupException("GitHub didn't answer", "Check your connection and try again. Nothing was changed.");
            } finally {
                try { if (File.Exists(partial)) File.Delete(partial); }
                catch (IOException) { }
                catch (UnauthorizedAccessException) { }
            }
        }

        static bool started;

        /// Where downloads go.
        static string Kept {
            get { return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "glaze", "updates"); }
        }
        /// Deletes the downloads that have done their work: Setup can't delete itself while it runs.
        internal static void Tidy(string folder, Version current) {
            if (!Directory.Exists(folder)) return;
            foreach (string file in Directory.GetFiles(folder, "GlazeSetup-*")) {
                Version version;
                string name = Path.GetFileName(file);
                int end = name.IndexOf("-x64.exe", StringComparison.Ordinal);
                if (end < 12 || !Version.TryParse(name.Substring(11, end - 11), out version) || version > current && !name.EndsWith(".part")) continue;
                try { File.Delete(file); }
                catch (IOException) { } // It is still running.
                catch (UnauthorizedAccessException) { }
            }
        }

        /// The notice for a version that was put off comes back after a day.
        static string LaterFile { get { return Path.Combine(Kept, "later.txt"); } }
        internal static bool PutOff(string file, Version version, DateTime now) {
            try { return File.Exists(file) && File.ReadAllText(file) == version.ToString() && now - File.GetLastWriteTimeUtc(file) < TimeSpan.FromDays(1); }
            catch (IOException) { return false; }
            catch (UnauthorizedAccessException) { return false; }
        }
        static void PutOff(Version version) {
            try {
                Directory.CreateDirectory(Path.GetDirectoryName(LaterFile));
                File.WriteAllText(LaterFile, version.ToString());
            } catch (IOException) { } catch (UnauthorizedAccessException) { }
        }

        /// A game, a film or a presentation fills the screen, or nobody is signed in to see it.
        static bool Busy() {
            int state;
            return SHQueryUserNotificationState(out state) == 0 && state >= 1 && state <= 4;
        }

        /// Whether this check may run. Asked for by hand while the notice is open, it brings that forward.
        static bool Claim(Mutex gate, bool owner, bool wait) {
            if (owner || !wait) return owner;
            if (SetupWindow.Front(Title)) return false;
            try { return gate.WaitOne(TimeSpan.FromSeconds(20)); }
            catch (AbandonedMutexException) { return true; }
        }

        const string Title = "Glaze updates";
        [DllImport("shell32.dll")] static extern int SHQueryUserNotificationState(out int state);
        [DllImport("user32.dll")] static extern bool AllowSetForegroundWindow(int process);

        static async Task<Version> Newest(Version current) {
            using (var client = Client(2 * 1024 * 1024)) return Latest(await client.GetStringAsync(Feed).ConfigureAwait(false), current);
        }

        static void Offer(SetupWindow window, Version current, Version newest) {
            window.Stage("Glaze " + newest + " is here", "You have " + current + ". Your settings stay as they are, and it is done in under a minute.",
                "Update", () => Download(window, current, newest));
            window.BeforeClosing("Later", null);
            window.Page("What's new", "https://github.com/Snowy7/glaze/releases/tag/v" + newest);
        }

        /// Asked for by hand: the window is there at once, and says what it finds.
        static async Task Look(SetupWindow window, Version current) {
            window.Counts = false;
            window.From(0);
            window.Working("Looking for updates", "You have Glaze " + current + ".", window.Leave);
            window.Step(0, "Asking GitHub", 0.9, 5000);
            Version newest;
            try { newest = await Newest(current); }
            catch (Exception e) {
                if (!(e is HttpRequestException || e is OperationCanceledException)) throw;
                throw new SetupException("GitHub didn't answer", "Glaze looks for updates there. Check your connection and try again.");
            }
            if (newest == current) window.Stage("You're up to date", "Glaze " + current + " is the newest there is.", "Done", null);
            else Offer(window, current, newest);
        }

        public static int Run(string[] args) {
            bool background = Array.IndexOf(args, "--background") >= 0;
            bool checkOnly = Array.IndexOf(args, "--check-only") >= 0;
            bool owner;
            using (var gate = new Mutex(true, @"Local\Glaze.Update.Check", out owner)) {
                if (!Claim(gate, owner, !background && !checkOnly)) return checkOnly ? 2 : 0;
                try {
                    var current = new Version(SetupWindow.VersionName);
                    if (!checkOnly) Tidy(Kept, current);
                    if (!background && !checkOnly) {
                        var asked = new SetupWindow(Title, false, false);
                        asked.Loaded += delegate { asked.Begin(() => Look(asked, current)); };
                        asked.Open();
                        return 0;
                    }
                    var newest = Newest(current).GetAwaiter().GetResult();
                    // Core asks again within the hour.
                    if (checkOnly || newest == current || Busy() || PutOff(LaterFile, newest, DateTime.UtcNow)) return 0;
                    var window = new SetupWindow(Title, true, false);
                    Offer(window, current, newest);
                    window.Open();
                    if (!started && window.Dismissed) PutOff(newest);
                    return 0;
                } finally {
                    gate.ReleaseMutex();
                }
            }
        }
    }
}
