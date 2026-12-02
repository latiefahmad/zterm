using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using uniffi.zterm_core;

namespace Zterm.Views;

/// <summary>Impor host dari PuTTY, WinSCP, MobaXterm, ~/.ssh/config, atau CSV sekaligus.</summary>
internal static class ImportHostsDialog
{
    public static async Task Show()
    {
        var M = App.Model;
        var body = new ContentControl { HorizontalContentAlignment = HorizontalAlignment.Stretch, Width = 520 };
        var error = new InfoBar { Severity = InfoBarSeverity.Error, IsClosable = false, IsOpen = false };
        var d = Ui.Dialog(L.T("Impor host"), Ui.Col(10, body, error), null, L.T("Batal"));

        ImportScan? scan = null;
        ImportedHost[] hosts = [];
        var picked = new HashSet<int>();

        void Fail(string msg) { error.Message = msg; error.IsOpen = true; }

        void Open(ImportScan s)
        {
            error.IsOpen = false;
            scan = s;
            hosts = M.ImportCheck(s.Hosts);
            picked = new HashSet<int>(Enumerable.Range(0, hosts.Length).Where(i => !hosts[i].Exists));
            if (hosts.Length == 0) { Fail(L.T("Tidak ada sesi SSH di sumber ini")); return; }
            Preview();
        }

        async Task PickFile()
        {
            var p = new Windows.Storage.Pickers.FileOpenPicker();
            WinRT.Interop.InitializeWithWindow.Initialize(p, App.Window!.Hwnd);
            foreach (var ext in new[] { ".reg", ".ini", ".mxtsessions", ".csv", ".txt", "*" }) p.FileTypeFilter.Add(ext);
            var f = await p.PickSingleFileAsync();
            if (f == null) return;
            try { Open(ZtermCoreMethods.ImportParse(await File.ReadAllBytesAsync(f.Path), f.Name)); }
            catch (Exception e) { Fail(Errors.Text(e)); }
        }

        UIElement SourceRow(string glyph, string title, string detail, Action click)
        {
            var row = Ui.Columns("Auto,*,Auto", 12,
                Ui.Icon(glyph, 16, Theme.AccentBrush),
                Ui.Col(2, Ui.Text(title, 13, FontWeights.SemiBold), Ui.Secondary(detail, 11.5, true)),
                Ui.Icon(G.ChevronRight, 11, Theme.Text3));
            var b = Ui.Plain(row, click, new Thickness(12, 10, 12, 10));
            b.Background = Theme.Card;
            b.HorizontalAlignment = HorizontalAlignment.Stretch;
            return b;
        }

        string Glyph(ImportFormat f) => f switch
        {
            ImportFormat.OpenSsh => G.Terminal,
            ImportFormat.WinScp => G.Folder,
            ImportFormat.Csv => G.Table,
            _ => G.Server,
        };

        // Langkah 1: pilih sumber
        void Chooser(ImportScan[]? sources)
        {
            d.Title = L.T("Impor host");
            d.PrimaryButtonText = "";
            d.CloseButtonText = L.T("Batal");
            d.DefaultButton = ContentDialogButton.Close;
            var list = Ui.Col(6);
            if (sources == null)
                list.Children.Add(Ui.Row(8, new ProgressRing { Width = 16, Height = 16, IsActive = true }, Ui.Secondary(L.T("Mencari sesi PuTTY, WinSCP, MobaXterm."))));
            else
                foreach (var s in sources)
                    list.Children.Add(SourceRow(Glyph(s.Format), s.Title, L.T("{} host", s.Hosts.Length), () => Open(s)));
            list.Children.Add(SourceRow(G.Document, L.T("Pilih file."), L.T("PuTTY/WinSCP .reg, WinSCP.ini, MobaXterm.ini/.mxtsessions, ssh config, CSV"), () => _ = PickFile()));
            if (sources is { Length: 0 })
                list.Children.Insert(0, Ui.Secondary(L.T("Tidak ada sesi PuTTY, WinSCP, atau MobaXterm yang ditemukan otomatis di komputer ini."), 12, true));
            body.Content = Ui.Col(12,
                Ui.Secondary(L.T("Pindahkan sesi dari aplikasi SSH lain sekaligus, tanpa mengisi satu per satu."), 13, true),
                list,
                Ui.Secondary(L.T("Dari Windows: PuTTY lewat regedit (ekspor HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions). WinSCP: Tools → Export/Backup Configuration. MobaXterm: klik kanan folder sesi → Export, atau salin MobaXterm.ini."), 11.5, true));
        }

        // Langkah 2: pratinjau
        var count = Ui.Secondary("", 12);
        void Preview()
        {
            d.Title = L.T("Impor dari {}", scan!.Title);
            d.CloseButtonText = L.T("Batal");
            d.DefaultButton = ContentDialogButton.Primary;
            var list = Ui.Col(2);
            void Render()
            {
                list.Children.Clear();
                for (var i = 0; i < hosts.Length; i++)
                {
                    var idx = i;
                    var h = hosts[i];
                    var on = picked.Contains(i);
                    var addr = (h.Username.Length > 0 ? h.Username + "@" : "") + h.Hostname + (h.Port == 22 ? "" : ":" + h.Port);
                    var badges = Ui.Row(6,
                        h.KeyPath != null ? Ui.Icon(G.Key, 11, Theme.Text2).With(x => ToolTipService.SetToolTip(x, L.T("Private key ikut diimpor ke Keychain"))) : null,
                        h.Password != null ? Ui.Icon(G.Lock, 11, Theme.Text2).With(x => ToolTipService.SetToolTip(x, L.T("Password tersimpan ikut diimpor"))) : null,
                        h.Exists ? Ui.Text(L.T("sudah ada"), 11, fg: Theme.Text3) : null);
                    var row = Ui.Columns("Auto,*,Auto", 10,
                        Ui.Icon(on || h.Exists ? G.Check : "", 14, on && !h.Exists ? Theme.AccentBrush : Theme.Text3),
                        Ui.Col(1,
                            Ui.Row(6, Ui.Text(h.Label, 13, FontWeights.Medium), h.Group is { Length: > 0 } g ? Ui.Text(g, 11, fg: Theme.Text3) : null),
                            Ui.Text(addr, 11, fg: Theme.Text2, mono: true)),
                        badges);
                    var b = Ui.Plain(row, () => { if (h.Exists) return; if (!picked.Remove(idx)) picked.Add(idx); Render(); }, new Thickness(10, 6, 10, 6));
                    b.Background = on && !h.Exists ? Theme.Brush(Theme.Accent, 0.1) : Theme.Card;
                    b.HorizontalAlignment = HorizontalAlignment.Stretch;
                    b.Opacity = h.Exists ? 0.55 : 1;
                    b.IsEnabled = !h.Exists;
                    list.Children.Add(b);
                }
                count.Text = L.T("{} dipilih", picked.Count);
                d.PrimaryButtonText = L.T("Impor {} host", picked.Count);
                d.IsPrimaryButtonEnabled = picked.Count > 0;
            }
            Render();
            var selectable = Enumerable.Range(0, hosts.Length).Where(i => !hosts[i].Exists).ToList();
            var all = Ui.Secondary(L.T("Pilih semua"), null, () =>
            {
                picked = picked.Count == selectable.Count ? new HashSet<int>() : new HashSet<int>(selectable);
                Render();
            });
            var summary = scan.Skipped > 0
                ? L.T("{} host SSH ditemukan — {} sesi non-SSH (RDP, FTP, Telnet, …) dilewati", hosts.Length, scan.Skipped)
                : L.T("{} host SSH ditemukan", hosts.Length);
            body.Content = Ui.Col(10,
                Ui.Row(8, Ui.IconBtn(G.Back, L.T("Kembali"), () => { scan = null; error.IsOpen = false; Chooser(_sources); }), Ui.Secondary(summary, 12.5, true)),
                new ScrollViewer { Content = list, Height = 320 },
                Ui.Columns("*,Auto", 8, count, all));
        }

        // Langkah 3: selesai
        void Done(ImportReport r)
        {
            d.Title = L.T("{} host diimpor", r.Added);
            d.PrimaryButtonText = "";
            d.CloseButtonText = L.T("Selesai");
            d.DefaultButton = ContentDialogButton.Close;
            var col = Ui.Col(6);
            if (r.KeysAdded > 0) col.Children.Add(Ui.Secondary(L.T("{} SSH key masuk Keychain", r.KeysAdded)));
            if (r.Skipped > 0) col.Children.Add(Ui.Secondary(L.T("{} host dilewati karena sudah ada", r.Skipped)));
            if (r.Warnings.Length > 0)
            {
                var w = Ui.Col(4, Ui.Text(L.T("Perlu dicek"), 12, FontWeights.SemiBold, Theme.Brush("#F2A65A")));
                foreach (var line in r.Warnings) w.Children.Add(Ui.Secondary(L.Msg(line), 12, true));
                col.Children.Add(new ScrollViewer { Content = w, MaxHeight = 180 });
            }
            body.Content = col;
        }

        d.PrimaryButtonClick += (_, a) =>
        {
            a.Cancel = true;
            if (scan == null) return;
            try { Done(M.ImportHosts(picked.OrderBy(i => i).Select(i => hosts[i]).ToArray())); }
            catch (Exception e) { Fail(Errors.Text(e)); }
        };

        Chooser(null);
        var show = d.ShowAsync();
        _sources = await Task.Run(() => ZtermCoreMethods.ImportDetect());
        if (scan == null) Chooser(_sources);
        await show;
    }

    private static ImportScan[]? _sources;
}
