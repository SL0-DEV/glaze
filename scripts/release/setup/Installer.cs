using System;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Security.Principal;
using System.Threading.Tasks;
using System.Windows.Forms;

namespace Glaze {
    internal static class Installer {
        internal static string Extract(string work) {
            using (var data = Assembly.GetExecutingAssembly().GetManifestResourceStream("Glaze.zip"))
            using (var zip = new ZipArchive(data, ZipArchiveMode.Read)) {
                zip.ExtractToDirectory(work);
            }
            return Path.Combine(work, "Glaze-" + SetupWindow.VersionName + "-windows-x64");
        }

        static void Install(string root) {
            var shell = Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe");
            var info = new ProcessStartInfo(shell, "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"" +
                Path.Combine(root, "install.ps1") + "\"") {
                UseShellExecute = false, CreateNoWindow = true, WorkingDirectory = root,
                RedirectStandardError = true, RedirectStandardOutput = true
            };
            using (var child = Process.Start(info)) {
                var output = child.StandardOutput.ReadToEndAsync();
                var errors = child.StandardError.ReadToEndAsync();
                child.WaitForExit();
                string error = errors.Result.Trim();
                if (child.ExitCode != 0) {
                    if (error.Length == 0) error = output.Result.Trim();
                    if (error.Length > 1200) error = error.Substring(0, 1200);
                    throw new InvalidOperationException("Setup could not finish.\n\n" + error);
                }
            }
        }

        public static int Run(SetupWindow window) {
            if (new WindowsPrincipal(WindowsIdentity.GetCurrent()).IsInRole(WindowsBuiltInRole.Administrator))
                throw new InvalidOperationException("Run Glaze Setup as your regular Windows user.");
            string folder = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                                         "Programs", "Glaze");
            bool upgrade = File.Exists(Path.Combine(folder, "glaze-install.json"));
            window.Text = "Glaze Setup";
            window.Stage(upgrade ? "Update Glaze" : "Install Glaze",
                upgrade ? "Glaze will close and reopen with your settings and widgets. Save any open edits in Studio and Files before continuing."
                        : "Install Glaze for your Windows account. Glaze will start at sign-in. Setup opens automatically so you can choose your desktop.",
                folder, upgrade ? "Update" : "Install", async delegate {
                    string work = Path.Combine(Path.GetTempPath(), "GlazeSetup-" + Guid.NewGuid().ToString("N"));
                    try {
                        window.Report("Unpacking Glaze...");
                        string root = await Task.Run(() => Extract(work));
                        window.Report("Checking files, installing Glaze and preparing widgets...");
                        await Task.Run(() => Install(root));
                        window.Stage("Glaze is ready", "Opening Glaze Studio.", folder, "Done", null);
                        window.Close();
                    } finally {
                        try { if (Directory.Exists(work)) Directory.Delete(work, true); }
                        catch (IOException) { }
                        catch (UnauthorizedAccessException) { }
                    }
                });
            Application.Run(window);
            return 0;
        }
    }
}
