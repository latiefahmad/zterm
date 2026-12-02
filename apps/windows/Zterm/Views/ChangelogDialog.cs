using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Documents;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;
using uniffi.zterm_core;

namespace Zterm.Views;

/// <summary>Riwayat semua versi (dari CHANGELOG.md / CHANGELOG.en.md yang ikut di core), terbaru dulu.</summary>
internal static class ChangelogDialog
{
    private static readonly HashSet<string> Open = [];

    public static async System.Threading.Tasks.Task Show()
    {
        var releases = ZtermCoreMethods.Changelog(L10n.English);
        if (Open.Count == 0 && releases.Length > 0) Open.Add(releases[0].Version);

        var list = Ui.Col(10);
        var toggleAll = new HyperlinkButton { Padding = new Thickness(0) };

        void Render()
        {
            list.Children.Clear();
            foreach (var r in releases) list.Children.Add(Card(r, Render));
            toggleAll.Content = Open.Count == releases.Length ? L.T("Tutup semua") : L.T("Buka semua");
        }
        toggleAll.Click += (_, _) =>
        {
            if (Open.Count == releases.Length) Open.Clear();
            else foreach (var r in releases) Open.Add(r.Version);
            Render();
        };
        Render();

        var head = Ui.Columns("Auto,*,Auto", 10,
            Ui.Text(L.T("Riwayat versi"), 18, FontWeights.Bold),
            Ui.Secondary(L.T("{} rilis", releases.Length)).With(t => t.VerticalAlignment = VerticalAlignment.Center),
            toggleAll);
        var body = Ui.Col(12, head, new ScrollViewer { Content = list, MaxHeight = 480 });
        body.Width = 520;

        var d = Ui.Dialog(L.T("Riwayat versi"), body, null, L.T("Selesai"));
        await d.ShowAsync();
    }

    private static UIElement Card(ChangelogRelease r, Action rerender)
    {
        var isCurrent = r.Version == Config.Version;
        var open = Open.Contains(r.Version);
        var changes = r.Sections.Sum(s => s.Items.Length);
        var header = Ui.Columns("Auto,Auto,Auto,*,Auto,Auto", 10,
            Ui.Text("v" + r.Version, 15, FontWeights.Bold),
            isCurrent ? Ui.Badge(L.T("VERSI INI"), Theme.Accent2) : null,
            Ui.Secondary(Date(r.Date)),
            null,
            open ? null : Ui.Text(L.T("{} perubahan", changes), 11, fg: Theme.Text3),
            Ui.Icon(open ? G.ChevronDown : G.ChevronRight, 11, Theme.Text2));
        var toggle = Ui.Plain(header, () => { if (!Open.Remove(r.Version)) Open.Add(r.Version); rerender(); }, new Thickness(16, 12, 16, 12));
        toggle.HorizontalAlignment = HorizontalAlignment.Stretch;
        toggle.HorizontalContentAlignment = HorizontalAlignment.Stretch;

        var col = Ui.Col(0, toggle);
        if (open)
        {
            var body = Ui.Col(14);
            body.Padding = new Thickness(16, 0, 16, 16);
            if (r.Summary is { } s) body.Children.Add(Rich(s, Theme.Text2));
            foreach (var sec in r.Sections)
            {
                var block = Ui.Col(8, Ui.Badge(sec.Title.ToUpperInvariant(), SectionColor(sec.Title)).With(b => b.HorizontalAlignment = HorizontalAlignment.Left));
                foreach (var item in sec.Items)
                {
                    block.Children.Add(Bullet(item.Text, 0, null));
                    foreach (var c in item.Children) block.Children.Add(Bullet(c, 18, Theme.Text2));
                }
                body.Children.Add(block);
            }
            col.Children.Add(body);
        }
        var card = Ui.Card(col, 0);
        if (isCurrent) { card.BorderBrush = Theme.Brush(Theme.Accent, 0.35); card.BorderThickness = new Thickness(1); }
        return card;
    }

    private static UIElement Bullet(string text, double indent, Brush? fg)
    {
        var dot = new Ellipse { Width = 5, Height = 5, Fill = Theme.Ink(0.45), VerticalAlignment = VerticalAlignment.Top, Margin = new Thickness(0, 8, 0, 0) };
        var g = Ui.Columns("Auto,*", 8, dot, Rich(text, fg));
        g.Margin = new Thickness(indent, 0, 0, 0);
        return g;
    }

    /// <summary>Markdown inline sederhana: **tebal**, *miring*, `kode`, [tautan](url).</summary>
    private static RichTextBlock Rich(string md, Brush? fg)
    {
        var p = new Paragraph();
        var i = 0;
        var plain = new System.Text.StringBuilder();
        void Flush() { if (plain.Length > 0) { p.Inlines.Add(new Run { Text = plain.ToString() }); plain.Clear(); } }
        while (i < md.Length)
        {
            if (md.AsSpan(i).StartsWith("**") && md.IndexOf("**", i + 2, StringComparison.Ordinal) is var e && e > i + 2)
            {
                Flush();
                var b = new Bold();
                b.Inlines.Add(new Run { Text = md[(i + 2)..e] });
                p.Inlines.Add(b);
                i = e + 2;
            }
            else if (md[i] == '`' && md.IndexOf('`', i + 1) is var ce && ce > i + 1)
            {
                Flush();
                p.Inlines.Add(new Run { Text = md[(i + 1)..ce], FontFamily = Theme.MonoFont });
                i = ce + 1;
            }
            else if (md[i] == '[' && md.IndexOf("](", i, StringComparison.Ordinal) is var mid && mid > i
                     && md.IndexOf(')', mid) is var close && close > mid && Uri.TryCreate(md[(mid + 2)..close], UriKind.Absolute, out var uri))
            {
                Flush();
                var h = new Hyperlink { NavigateUri = uri };
                h.Inlines.Add(new Run { Text = md[(i + 1)..mid] });
                p.Inlines.Add(h);
                i = close + 1;
            }
            else if (md[i] == '*' && i + 1 < md.Length && md[i + 1] != ' ' && md.IndexOf('*', i + 1) is var ie && ie > i + 1)
            {
                Flush();
                var it = new Italic();
                it.Inlines.Add(new Run { Text = md[(i + 1)..ie] });
                p.Inlines.Add(it);
                i = ie + 1;
            }
            else plain.Append(md[i++]);
        }
        Flush();
        var rt = new RichTextBlock { FontSize = 13, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true };
        if (fg != null) rt.Foreground = fg;
        rt.Blocks.Add(p);
        return rt;
    }

    private static string SectionColor(string title) => title.ToLowerInvariant() switch
    {
        "baru" or "new" or "ditambahkan" or "added" => Theme.Accent,
        "diperbaiki" or "fixed" => "#F2A65A",
        _ => Theme.Accent3,
    };

    /// <summary>"2026-11-30" → "30 Nov 2026" / "Nov 30, 2026".</summary>
    private static string Date(string iso) =>
        DateTime.TryParseExact(iso, "yyyy-MM-dd", CultureInfo.InvariantCulture, DateTimeStyles.None, out var d)
            ? d.ToString("d MMM yyyy", new CultureInfo(L10n.English ? "en-US" : "id-ID"))
            : iso;
}
