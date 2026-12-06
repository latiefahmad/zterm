using System;
using Microsoft.UI.Input;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Windows.System;
using Windows.UI.Core;

namespace Zterm.Views;

/// <summary>Panel kanan untuk chat AI per tab terminal. Percakapan hanya di memori sesi.</summary>
internal sealed class AiChatPanel : Grid
{
    private readonly AppModel M = App.Model;
    private readonly TerminalSession _session;
    private readonly AiChat _chat;
    private readonly Action _onChange;
    private readonly StackPanel _messages = Ui.Col(10);
    private readonly ScrollViewer _scroll;
    private readonly TextBlock _subtitle;
    private readonly Border _error;
    private readonly TextBlock _errorText;
    private readonly TextBox _box;
    private readonly Button _send;
    private readonly Button _stop;
    private readonly Button _retrySave;
    private readonly CheckBox _context;
    private int _shown = -1;
    private int _lastIndex = -1;
    private TextBlock? _lastText;

    public AiChatPanel(TerminalSession session)
    {
        _session = session;
        _chat = session.Chat;
        Width = 360;
        Background = Theme.Panel;
        BorderBrush = Theme.Ink(0.07);
        BorderThickness = new Thickness(1, 0, 0, 0);

        _subtitle = Ui.Secondary("", 11);
        var title = Ui.Col(1, Ui.Text(L.T("Chat AI"), 14, FontWeights.SemiBold), _subtitle);
        _retrySave = Ui.IconBtn(G.Refresh, L.T("Coba simpan lagi"), () => _chat.RetrySave(), size: 11);
        _retrySave.Visibility = Visibility.Collapsed;
        var head = Ui.Columns("Auto,*,Auto,Auto,Auto,Auto", 8,
            Ui.TintIcon(G.Sparkle, Theme.Accent, 30, 13, 9), title, _retrySave,
            Ui.IconBtn(G.History, L.T("Riwayat chat"), () => M.ToggleChatHistory(true), size: 11),
            Ui.IconBtn(G.Add, L.T("Percakapan baru"), () => _chat.Clear(), size: 11),
            Ui.IconBtn(G.Close, L.T("Tutup panel chat"), () => M.ToggleAiChat(false), size: 10));
        head.Padding = new Thickness(14, 12, 10, 12);

        _scroll = new ScrollViewer
        {
            Content = new Border { Child = _messages, Padding = new Thickness(14, 12, 14, 12) },
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
            HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled,
            HorizontalScrollMode = ScrollMode.Disabled,
        };

        _errorText = Ui.Text("", 11.5, fg: Theme.Brush(Theme.Orange), wrap: true);
        _error = new Border
        {
            Child = _errorText, Background = Theme.Brush(Theme.Orange, 0.1), CornerRadius = new CornerRadius(8),
            Padding = new Thickness(10, 8, 10, 8), Visibility = Visibility.Collapsed
        };

        _context = new CheckBox
        {
            Content = Ui.Text(L.T("Sertakan konteks terminal"), 11.5, fg: Theme.Text2),
            IsChecked = _chat.IncludeContext, MinWidth = 0, Padding = new Thickness(0)
        };
        _context.Checked += (_, _) => _chat.IncludeContext = true;
        _context.Unchecked += (_, _) => _chat.IncludeContext = false;
        var preview = Ui.IconBtn(G.Eye, L.T("Pratinjau konteks"), () => AiContextDialog.Show(_session), size: 11);
        var ctxRow = Ui.Columns("*,Auto", 2, _context, preview);

        _box = new TextBox
        {
            PlaceholderText = L.T("Tulis pertanyaan…"), Text = _chat.Draft, AcceptsReturn = true,
            TextWrapping = TextWrapping.Wrap, MinHeight = 64, MaxHeight = 140,
            VerticalContentAlignment = VerticalAlignment.Top
        };
        _box.TextChanged += (_, _) => _chat.Draft = _box.Text;
        _box.KeyDown += (_, e) =>
        {
            if (e.Key != VirtualKey.Enter) return;
            var shift = InputKeyboardSource.GetKeyStateForCurrentThread(VirtualKey.Shift).HasFlag(CoreVirtualKeyStates.Down);
            if (shift) return;
            e.Handled = true;
            Send();
        };

        _send = Ui.Primary(L.T("Kirim"), G.Sparkle, Send);
        _stop = Ui.Secondary(L.T("Hentikan"), G.Stop, () => _chat.Stop(), Theme.Brush(Theme.Orange));
        _stop.Visibility = Visibility.Collapsed;
        var buttons = Ui.Row(8, _send, _stop);
        buttons.HorizontalAlignment = HorizontalAlignment.Right;

        var bottom = Ui.Col(8, _error, ctxRow, _box, buttons);
        bottom.Padding = new Thickness(12, 10, 12, 12);

        Children.Add(Ui.Rows("Auto,Auto,*,Auto", 0, head, Ui.Divider(), _scroll, bottom));

        _onChange = () =>
        {
            if (_chat.Entries.Count != _shown) RenderMessages();
            else UpdateStreamingText();
            UpdateStatus();
        };
        _chat.Changed += _onChange;
        Unloaded += (_, _) => _chat.Changed -= _onChange;

        RenderMessages();
        UpdateStatus();
    }

    private void Send()
    {
        var text = _box.Text;
        if (!_chat.Send(_session, text)) return;
        _box.Text = "";
        _box.Focus(FocusState.Programmatic);
    }

    private void RenderMessages()
    {
        _messages.Children.Clear();
        _lastIndex = -1;
        _lastText = null;
        _shown = _chat.Entries.Count;
        if (_shown == 0)
        {
            _messages.Children.Add(EmptyState());
            return;
        }
        for (int i = 0; i < _shown; i++) AddBubble(_chat.Entries[i], i);
        ScrollToEnd();
    }

    private FrameworkElement EmptyState()
    {
        var col = Ui.Col(8,
            Ui.Icon(G.Sparkle, 26, Theme.Brush(Theme.Accent, 0.85)),
            Ui.Text(L.T("Belum ada percakapan"), 13, FontWeights.SemiBold),
            Ui.Secondary(L.T("Tanya tentang perintah, error, atau isi terminal."), 11.5, true));
        col.HorizontalAlignment = HorizontalAlignment.Center;
        col.Margin = new Thickness(0, 36, 0, 0);
        col.Width = 280;
        foreach (var child in col.Children)
            if (child is TextBlock t) t.TextAlignment = TextAlignment.Center;

        if (!M.AiReady)
        {
            var hint = Ui.Secondary(L.T("Atur penyedia AI dulu di halaman Akun."), 11.5, true);
            hint.TextAlignment = TextAlignment.Center;
            hint.Margin = new Thickness(0, 6, 0, 2);
            col.Children.Add(hint);
            var open = Ui.Secondary(L.T("Buka pengaturan"), G.Settings, () => { M.ToggleAiChat(false); M.Navigate(Section.Account); });
            open.HorizontalAlignment = HorizontalAlignment.Center;
            col.Children.Add(open);
        }
        return col;
    }

    private void AddBubble(AiChat.Entry entry, int index)
    {
        var text = Ui.Text(entry.Text.Length > 0 ? entry.Text : "…", 12.5, wrap: true);
        text.IsTextSelectionEnabled = true;
        if (entry.Role == "user")
        {
            var bubble = new Border
            {
                Child = text, Background = Theme.Brush(Theme.Accent, 0.16), CornerRadius = new CornerRadius(10),
                Padding = new Thickness(10, 8, 10, 8), HorizontalAlignment = HorizontalAlignment.Right, MaxWidth = 300
            };
            _messages.Children.Add(bubble);
            return;
        }

        var copy = Ui.IconBtn(G.Copy, L.T("Salin jawaban"), () =>
        {
            Ui.CopyText(_chat.Entries[index].Text);
            M.Flash(L.T("Jawaban disalin"));
        }, size: 10);
        var header = Ui.Columns("*,Auto", 4,
            Ui.Row(6, Ui.Icon(G.Sparkle, 11, Theme.AccentBrush), Ui.Text("AI", 10.5, FontWeights.SemiBold, fg: Theme.Text2)), copy);
        var body = Ui.Col(4, header, text);
        var card = new Border
        {
            Child = body, Background = Theme.Card, BorderBrush = Theme.CardStroke, BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(10), Padding = new Thickness(10, 7, 10, 9),
            HorizontalAlignment = HorizontalAlignment.Left, MaxWidth = 320
        };
        _messages.Children.Add(card);
        if (index == _chat.Entries.Count - 1)
        {
            _lastIndex = index;
            _lastText = text;
        }
    }

    private void UpdateStreamingText()
    {
        if (_lastText == null || _lastIndex < 0 || _lastIndex >= _chat.Entries.Count) return;
        var text = _chat.Entries[_lastIndex].Text;
        if (text.Length == 0 || text == _lastText.Text) return;
        _lastText.Text = text;
        ScrollToEnd();
    }

    private void UpdateStatus()
    {
        var cfg = M.AiConfig;
        _subtitle.Text = _chat.IsStreaming ? L.T("Menjawab…")
            : _chat.HasPendingSave ? (_chat.IsSaving ? L.T("Menyimpan…") : L.T("Belum tersimpan"))
            : cfg.HasKey && !string.IsNullOrWhiteSpace(cfg.Model) ? cfg.Model
            : L.T("Belum diatur");
        _subtitle.Foreground = _chat.SaveError != null ? Theme.Brush(Theme.Orange) : Theme.Text2;
        ToolTipService.SetToolTip(_subtitle, _chat.SaveError ?? "");
        _retrySave.Visibility = _chat.SaveError != null && _chat.HasPendingSave
            ? Visibility.Visible : Visibility.Collapsed;
        _error.Visibility = _chat.Error is { Length: > 0 } ? Visibility.Visible : Visibility.Collapsed;
        _errorText.Text = _chat.Error ?? "";
        _send.Visibility = _chat.IsStreaming ? Visibility.Collapsed : Visibility.Visible;
        _stop.Visibility = _chat.IsStreaming ? Visibility.Visible : Visibility.Collapsed;
    }

    private void ScrollToEnd()
    {
        DispatcherQueue.TryEnqueue(() =>
        {
            _scroll.UpdateLayout();
            _scroll.ChangeView(null, _scroll.ScrollableHeight, null, true);
        });
    }
}
