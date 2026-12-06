using System;
using System.Linq;
using System.Threading.Tasks;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using uniffi.zterm_core;

namespace Zterm.Views;

/// <summary>
/// Panel kanan untuk riwayat chat terenkripsi di Google Drive.
/// Percakapan dibuka read-only; "Lanjutkan" membuat fork baru untuk tab aktif.
/// </summary>
internal sealed class ChatHistoryPanel : Grid
{
    private readonly AppModel M = App.Model;
    private readonly StackPanel _content = Ui.Col(10);
    private readonly ScrollViewer _scroll;
    private readonly TextBlock _subtitle;
    private readonly Border _banner;
    private readonly TextBlock _bannerText;
    private ChatList? _lastList;
    private ChatConversation? _open;
    private ChatEntry? _openEntry;
    private int _generation;
    private bool _needSignIn;

    public ChatHistoryPanel()
    {
        Width = 360;
        Background = Theme.Panel;
        BorderBrush = Theme.Ink(0.07);
        BorderThickness = new Thickness(1, 0, 0, 0);

        _subtitle = Ui.Secondary("", 11);
        var head = Ui.Columns("Auto,*,Auto,Auto", 8,
            Ui.TintIcon(G.History, Theme.Accent, 30, 13, 9),
            Ui.Col(1, Ui.Text(L.T("Riwayat chat"), 14, FontWeights.SemiBold), _subtitle),
            Ui.IconBtn(G.Refresh, L.T("Muat ulang riwayat"), () => _ = LoadAsync(), size: 11),
            Ui.IconBtn(G.Close, L.T("Tutup panel riwayat"), () => M.ToggleChatHistory(false), size: 10));
        head.Padding = new Thickness(14, 12, 10, 12);

        _bannerText = Ui.Text("", 11, wrap: true);
        _banner = new Border
        {
            Child = _bannerText, Background = Theme.Brush(Theme.Orange, 0.1), CornerRadius = new CornerRadius(8),
            Padding = new Thickness(10, 7, 10, 7), Margin = new Thickness(12, 0, 12, 8),
            Visibility = Visibility.Collapsed
        };

        _scroll = new ScrollViewer
        {
            Content = new Border { Child = _content, Padding = new Thickness(14, 12, 14, 14) },
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
            HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled,
            HorizontalScrollMode = ScrollMode.Disabled,
        };

        Children.Add(Ui.Rows("Auto,Auto,*", 0, head, _banner, _scroll));
        Unloaded += (_, _) => _generation++;
        _ = LoadAsync();
    }

    private async Task LoadAsync()
    {
        var gen = ++_generation;
        _open = null;
        _openEntry = null;
        _needSignIn = false;
        SetBanner(null);

        var archive = M.Chats;
        if (archive == null)
        {
            _subtitle.Text = "";
            ShowUnavailable(L.T("Arsip chat belum siap. Buka vault lalu coba lagi."));
            return;
        }

        // Cache tampil lebih dulu; Drive menyusul tanpa mengosongkan panel.
        var cached = archive.Cached();
        if (cached != null)
        {
            _lastList = cached;
            _subtitle.Text = cached.Entries.Length == 0
                ? L.T("Belum ada riwayat") : L.T("{} percakapan", cached.Entries.Length);
            SetBanner(L.T("Daftar dari cache. Sinkron terakhir {}.",
                Ui.Relative(Ui.FromMs(cached.SyncedAt))));
            ShowList(cached);
        }
        else
        {
            ShowLoading(L.T("Memuat riwayat…"));
        }

        string? token = null;
        string? error = null;
        try { token = await AppModel.ChatToken(); }
        catch (Exception e) { error = Errors.Text(e); _needSignIn = true; }

        ChatList? list = null;
        if (token != null)
        {
            try { list = await archive.List(token); }
            catch (CoreException.GoogleAuth e) { error = Errors.Text(e); _needSignIn = true; }
            catch (CoreException.GoogleScope e) { error = Errors.Text(e); _needSignIn = true; GoogleTokens.MarkDriveFileScope(false); }
            catch (Exception e) { error = Errors.Text(e); }
        }
        if (gen != _generation) return;

        var fromCache = false;
        if (list == null)
        {
            list = cached;
            fromCache = list != null;
        }
        if (list == null)
        {
            _subtitle.Text = "";
            ShowUnavailable(error ?? L.T("Masuk Google untuk membuka riwayat chat di perangkat lain."));
            return;
        }

        _lastList = list;
        fromCache |= list.FromCache;
        _subtitle.Text = list.Entries.Length == 0 ? L.T("Belum ada riwayat") : L.T("{} percakapan", list.Entries.Length);
        if (fromCache || error != null)
            SetBanner(L.T("Daftar dari cache. Sinkron terakhir {}.", Ui.Relative(Ui.FromMs(list.SyncedAt))));
        else if (list.Unreadable > 0)
            SetBanner(L.T(
                "{} indeks perangkat tidak terbaca. Pastikan semua perangkat memakai vault dan kunci yang sama.",
                list.Unreadable));
        else
            SetBanner(null);
        ShowList(list);
    }

    private void ShowList(ChatList list)
    {
        _open = null;
        _openEntry = null;
        _content.Children.Clear();

        if (list.Entries.Length == 0)
        {
            var empty = Ui.Col(8,
                Ui.Icon(G.History, 26, Theme.Brush(Theme.Accent, 0.85)),
                Ui.Text(L.T("Belum ada riwayat chat"), 13, FontWeights.SemiBold),
                Ui.Secondary(L.T("Percakapan tersimpan otomatis setelah jawaban AI selesai."), 11.5, true));
            empty.HorizontalAlignment = HorizontalAlignment.Center;
            empty.Margin = new Thickness(0, 36, 0, 0);
            empty.Width = 280;
            foreach (var child in empty.Children)
                if (child is TextBlock t) t.TextAlignment = TextAlignment.Center;
            _content.Children.Add(empty);
            return;
        }

        foreach (var entry in list.Entries.OrderByDescending(e => e.UpdatedAt))
            _content.Children.Add(EntryCard(entry));
        ScrollTop();
    }

    private FrameworkElement EntryCard(ChatEntry entry)
    {
        var title = Ui.Text(entry.Title.Length > 0 ? entry.Title : L.T("Percakapan"), 12.5, FontWeights.SemiBold, wrap: true);
        var meta = Ui.Secondary($"{entry.Source} · {Ui.Relative(Ui.FromMs(entry.UpdatedAt))}", 10.5, true);
        var device = Ui.Secondary(entry.DeviceName, 10.5);
        var content = Ui.Columns("*,Auto", 8,
            Ui.Col(3, title, meta, device), Ui.Icon(G.ChevronRight, 11, Theme.Text3));
        var card = Ui.Plain(content, () => _ = OpenAsync(entry), new Thickness(10));
        card.Background = Theme.Card;
        card.BorderBrush = Theme.CardStroke;
        card.BorderThickness = new Thickness(1);
        card.CornerRadius = new CornerRadius(10);
        card.HorizontalAlignment = HorizontalAlignment.Stretch;
        ToolTipService.SetToolTip(card, L.T("Buka percakapan"));
        return card;
    }

    private async Task OpenAsync(ChatEntry entry)
    {
        if (M.Chats is not { } archive) return;
        var gen = ++_generation;
        SetBanner(null);
        ShowLoading(L.T("Membuka percakapan…"));
        try
        {
            var token = await AppModel.ChatToken();
            var conversation = await archive.Load(token, entry);
            if (gen != _generation) return;
            _open = conversation;
            _openEntry = entry;
            ShowDetail(conversation, entry);
        }
        catch (CoreException.GoogleAuth e)
        {
            if (gen != _generation) return;
            _needSignIn = true;
            ShowOpenError(Errors.Text(e), entry);
        }
        catch (CoreException.GoogleScope e)
        {
            if (gen != _generation) return;
            _needSignIn = true;
            GoogleTokens.MarkDriveFileScope(false);
            ShowOpenError(Errors.Text(e), entry);
        }
        catch (NotSignedInException e)
        {
            if (gen != _generation) return;
            _needSignIn = true;
            ShowOpenError(Errors.Text(e), entry);
        }
        catch (Exception e)
        {
            if (gen != _generation) return;
            ShowOpenError(Errors.Text(e), entry);
        }
    }

    private void ShowDetail(ChatConversation conversation, ChatEntry entry)
    {
        _subtitle.Text = L.T("Hanya baca");
        _content.Children.Clear();

        var back = Ui.Secondary(L.T("Kembali"), G.Back, BackToList);
        back.HorizontalAlignment = HorizontalAlignment.Left;
        _content.Children.Add(back);

        var title = Ui.Text(conversation.Title.Length > 0 ? conversation.Title : L.T("Percakapan"), 14, FontWeights.SemiBold, wrap: true);
        var meta = Ui.Secondary($"{conversation.Source} · {entry.DeviceName} · {Ui.Relative(Ui.FromMs(conversation.UpdatedAt))}", 10.5, true);
        _content.Children.Add(Ui.Col(4, Ui.Row(8, Ui.Badge(L.T("Hanya baca")), title), meta));

        var actions = Ui.Row(6,
            Ui.Primary(L.T("Lanjutkan"), G.Play, Continue),
            Ui.Secondary(L.T("Ekspor"), G.Export, () => _ = ExportAsync()),
            Ui.IconBtn(G.Delete, L.T("Hapus riwayat"), () => _ = DeleteAsync(), Theme.Brush(Theme.Red), 12));
        actions.HorizontalAlignment = HorizontalAlignment.Left;
        _content.Children.Add(actions);
        _content.Children.Add(Ui.Divider());

        foreach (var message in conversation.Messages)
        {
            if (message.Content.Length == 0) continue;
            _content.Children.Add(MessageBubble(message));
        }
        if (conversation.Messages.Length == 0)
            _content.Children.Add(Ui.Secondary(L.T("Percakapan ini tidak berisi pesan."), 11.5, true));
        ScrollTop();
    }

    private FrameworkElement MessageBubble(ChatMessage message)
    {
        var text = Ui.Text(message.Content, 12.5, wrap: true);
        text.IsTextSelectionEnabled = true;
        if (message.Role == "user")
        {
            return new Border
            {
                Child = text, Background = Theme.Brush(Theme.Accent, 0.16), CornerRadius = new CornerRadius(10),
                Padding = new Thickness(10, 8, 10, 8), HorizontalAlignment = HorizontalAlignment.Right, MaxWidth = 300
            };
        }

        var copy = Ui.IconBtn(G.Copy, L.T("Salin jawaban"), () =>
        {
            Ui.CopyText(message.Content);
            M.Flash(L.T("Jawaban disalin"));
        }, size: 10);
        var header = Ui.Columns("*,Auto", 4,
            Ui.Row(6, Ui.Icon(G.Sparkle, 11, Theme.AccentBrush), Ui.Text("AI", 10.5, FontWeights.SemiBold, fg: Theme.Text2)), copy);
        return new Border
        {
            Child = Ui.Col(4, header, text), Background = Theme.Card, BorderBrush = Theme.CardStroke,
            BorderThickness = new Thickness(1), CornerRadius = new CornerRadius(10), Padding = new Thickness(10, 7, 10, 9),
            HorizontalAlignment = HorizontalAlignment.Left, MaxWidth = 320
        };
    }

    private void BackToList()
    {
        _generation++;
        if (_lastList is { } list)
        {
            _subtitle.Text = list.Entries.Length == 0 ? L.T("Belum ada riwayat") : L.T("{} percakapan", list.Entries.Length);
            ShowList(list);
        }
        else _ = LoadAsync();
    }

    private void Continue()
    {
        if (_open is not { } conversation) return;
        if (M.Chats is not { } archive) return;
        try
        {
            M.ContinueChat(archive.ForkConversation(conversation));
        }
        catch (Exception e)
        {
            M.Flash(Errors.Text(e));
        }
    }

    private async Task ExportAsync()
    {
        if (_open is not { } conversation || M.Chats is not { } archive) return;
        var name = ZtermCoreMethods.ChatExportName(conversation);
        if (name.EndsWith(".md", StringComparison.OrdinalIgnoreCase)) name = name[..^3];
        var picker = new Windows.Storage.Pickers.FileSavePicker { SuggestedFileName = name };
        WinRT.Interop.InitializeWithWindow.Initialize(picker, App.Window!.Hwnd);
        picker.FileTypeChoices.Add("Markdown", [".md"]);
        var file = await picker.PickSaveFileAsync();
        if (file == null) return;
        try
        {
            archive.ExportMarkdown(conversation, file.Path);
            M.Flash(L.T("Disimpan ke {}", file.Name));
        }
        catch (Exception e)
        {
            M.Flash(L.T("Gagal mengekspor: {}", Errors.Text(e)));
        }
    }

    private async Task DeleteAsync()
    {
        if (_openEntry is not { } entry) return;
        if (!await Ui.Confirm(L.T("Hapus riwayat chat"), L.T("Hapus percakapan ini? Tindakan ini tidak bisa dibatalkan."), L.T("Hapus")))
            return;
        if (M.Chats is not { } archive) return;
        try
        {
            var token = await AppModel.ChatToken();
            await archive.Delete(token, entry);
            AiChat.ForgetArchive(entry.Id);
            M.Flash(L.T("Riwayat dihapus"));
            _open = null;
            _openEntry = null;
            await LoadAsync();
        }
        catch (Exception e)
        {
            M.Flash(L.T("Gagal menghapus riwayat: {}", Errors.Text(e)));
        }
    }

    private async Task SignInAsync()
    {
        try { await M.SignInGoogle(); }
        catch (AuthCancelledException) { return; }
        catch (Exception e) { M.Flash(Errors.Text(e)); return; }
        await LoadAsync();
    }

    private void ShowLoading(string text)
    {
        _content.Children.Clear();
        var ring = new ProgressRing { IsActive = true, Width = 18, Height = 18 };
        var row = Ui.Row(8, ring, Ui.Secondary(text, 11.5));
        row.HorizontalAlignment = HorizontalAlignment.Center;
        row.Margin = new Thickness(0, 30, 0, 0);
        _content.Children.Add(row);
    }

    private void ShowUnavailable(string message)
    {
        _content.Children.Clear();
        var col = Ui.Col(9,
            Ui.Icon(G.Cloud, 26, Theme.Brush(Theme.Accent, 0.85)),
            Ui.Text(L.T("Riwayat chat"), 13, FontWeights.SemiBold),
            Ui.Secondary(message, 11.5, true));
        col.HorizontalAlignment = HorizontalAlignment.Center;
        col.Margin = new Thickness(0, 34, 0, 0);
        col.Width = 280;
        foreach (var child in col.Children)
            if (child is TextBlock t) t.TextAlignment = TextAlignment.Center;

        if (_needSignIn)
        {
            var signIn = Ui.Primary(L.T("Masuk Google"), G.Cloud, () => _ = SignInAsync());
            signIn.HorizontalAlignment = HorizontalAlignment.Center;
            col.Children.Add(signIn);
        }
        var retry = Ui.Secondary(L.T("Coba lagi"), G.Refresh, () => _ = LoadAsync());
        retry.HorizontalAlignment = HorizontalAlignment.Center;
        col.Children.Add(retry);
        var settings = Ui.Secondary(L.T("Buka pengaturan"), G.Settings, () =>
        {
            M.ToggleChatHistory(false);
            M.Navigate(Section.Account);
        });
        settings.HorizontalAlignment = HorizontalAlignment.Center;
        col.Children.Add(settings);
        _content.Children.Add(col);
        ScrollTop();
    }

    private void ShowOpenError(string message, ChatEntry entry)
    {
        _subtitle.Text = "";
        _content.Children.Clear();
        var back = Ui.Secondary(L.T("Kembali"), G.Back, BackToList);
        back.HorizontalAlignment = HorizontalAlignment.Left;
        _content.Children.Add(back);
        var col = Ui.Col(8,
            Ui.Icon(G.Warning, 24, Theme.Brush(Theme.Orange)),
            Ui.Text(L.T("Gagal membuka percakapan"), 13, FontWeights.SemiBold),
            Ui.Secondary(message, 11.5, true));
        if (_needSignIn)
        {
            var signIn = Ui.Primary(L.T("Masuk Google"), G.Cloud, () => _ = SignInThenOpenAsync(entry));
            signIn.HorizontalAlignment = HorizontalAlignment.Left;
            col.Children.Add(signIn);
        }
        var retry = Ui.Primary(L.T("Coba lagi"), G.Refresh, () => _ = OpenAsync(entry));
        retry.HorizontalAlignment = HorizontalAlignment.Left;
        col.Children.Add(retry);
        _content.Children.Add(col);
        ScrollTop();
    }

    private async Task SignInThenOpenAsync(ChatEntry entry)
    {
        try { await M.SignInGoogle(); }
        catch (AuthCancelledException) { return; }
        catch (Exception e) { M.Flash(Errors.Text(e)); return; }
        _needSignIn = false;
        await OpenAsync(entry);
    }

    private void SetBanner(string? text)
    {
        _bannerText.Text = text ?? "";
        _banner.Visibility = string.IsNullOrEmpty(text) ? Visibility.Collapsed : Visibility.Visible;
    }

    private void ScrollTop() => DispatcherQueue.TryEnqueue(() =>
    {
        _scroll.UpdateLayout();
        _scroll.ChangeView(null, 0, null, true);
    });
}
