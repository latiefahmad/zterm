using System;
using System.Globalization;
using System.Text;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using uniffi.zterm_core;

namespace Zterm;

/// <summary>Pratinjau konteks terminal untuk AI: ANSI dibersihkan, rahasia disamarkan, siap disalin.</summary>
internal static class AiContextDialog
{
    public static async void Show(TerminalSession session)
    {
        AiContext ctx;
        try
        {
            ctx = session.PrepareAiContext();
        }
        catch (Exception e)
        {
            App.Model.Flash(L.T("Gagal menyiapkan konteks: {}", e.Message));
            return;
        }

        var text = BuildText(session, ctx);
        var box = new TextBox
        {
            Text = text,
            IsReadOnly = true,
            AcceptsReturn = true,
            TextWrapping = TextWrapping.NoWrap,
            FontFamily = Theme.MonoFont,
            FontSize = 12,
            MinHeight = 300,
            MaxHeight = 420,
            IsSpellCheckEnabled = false,
            IsTextPredictionEnabled = false,
            PlaceholderText = L.T("Belum ada output untuk dijadikan konteks.")
        };
        ScrollViewer.SetHorizontalScrollBarVisibility(box, ScrollBarVisibility.Auto);
        ScrollViewer.SetVerticalScrollBarVisibility(box, ScrollBarVisibility.Auto);

        var stats = Ui.Row(8,
            Ui.Badge(L.T("{} karakter", ctx.CapturedChars.ToString("N0", CultureInfo.InvariantCulture)), Theme.Accent2),
            ctx.Redactions > 0
                ? Ui.Badge(L.T("{} rahasia disamarkan", ctx.Redactions), Theme.Orange)
                : Ui.Badge(L.T("Tidak ada rahasia terdeteksi"), "#94A3B8"),
            ctx.Truncated ? Ui.Badge(L.T("Output lama dipotong"), Theme.Orange) : null);

        var body = Ui.Col(12,
            Ui.Secondary(L.T("Pratinjau konteks terminal. Rahasia yang dikenali sudah disamarkan otomatis — periksa sekali lagi sebelum ditempel ke AI."), 12.5, true),
            stats,
            box,
            Ui.Secondary(L.T("Hanya teks di kotak ini yang disalin. Tidak ada data yang dikirim ke mana pun."), 11.5, true));
        body.Width = 660;

        var dialog = Ui.Dialog(L.T("Konteks untuk AI"), body, L.T("Salin"), L.T("Tutup"));
        dialog.Resources["ContentDialogMaxWidth"] = 740.0;
        dialog.IsPrimaryButtonEnabled = ctx.Text.Length > 0;
        dialog.PrimaryButtonClick += (_, _) =>
        {
            Ui.CopyText(text);
            App.Model.Flash(L.T("Konteks AI disalin"));
        };
        await dialog.ShowAsync();
    }

    /// <summary>Header netral berbahasa Inggris supaya konteks siap ditempel ke AI mana pun.</summary>
    private static string BuildText(TerminalSession session, AiContext ctx)
    {
        var connection = session.IsLocal
            ? "local shell (" + session.Local!.Name + ")"
            : App.Model.HideAddresses
                ? session.Host.Username + "@***"
                : session.Host.Address();

        var sb = new StringBuilder();
        sb.Append("Zterm terminal context\n");
        sb.Append("Host: ").Append(session.Host.Title()).Append('\n');
        sb.Append("Connection: ").Append(connection).Append('\n');
        sb.Append("Captured: ").Append(ctx.CapturedChars.ToString(CultureInfo.InvariantCulture)).Append(" chars\n");
        sb.Append("Redacted: ").Append(ctx.Redactions.ToString(CultureInfo.InvariantCulture))
          .Append(ctx.Redactions == 1 ? " secret\n" : " secrets\n");
        if (ctx.Truncated) sb.Append("Truncated: yes (older output omitted)\n");
        sb.Append('\n').Append(ctx.Text);
        return sb.ToString();
    }
}
