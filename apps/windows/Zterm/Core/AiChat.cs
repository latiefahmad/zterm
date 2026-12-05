using System;
using System.Collections.Generic;
using System.Threading.Tasks;
using Microsoft.UI.Dispatching;
using uniffi.zterm_core;

namespace Zterm;

/// <summary>Jembatan streaming core → UI. Deltas diantrekan ke thread UI.</summary>
internal sealed class AiChatSink(DispatcherQueue dq, Action<string> onDelta) : AiStreamSink
{
    private volatile bool _cancelled;

    public bool Cancelled => _cancelled;
    public void Cancel() => _cancelled = true;
    public bool IsCancelled() => _cancelled;
    public void OnDelta(string text) => dq.TryEnqueue(() => onDelta(text));
}

/// <summary>
/// Satu percakapan AI untuk satu tab terminal, disimpan di memori sesi.
/// Kunci API tetap di core; kelas ini hanya mengirim pesan dan menerima teks.
/// </summary>
internal sealed class AiChat
{
    internal sealed record Entry(string Role, string Text);

    private readonly List<Entry> _entries = [];
    private readonly DispatcherQueue _dq;
    private AiChatSink? _sink;
    private int _generation;

    public AiChat(DispatcherQueue dq) => _dq = dq;

    public event Action? Changed;

    public IReadOnlyList<Entry> Entries => _entries;
    public bool IncludeContext { get; set; } = true;
    public string Draft { get; set; } = "";
    public bool IsStreaming { get; private set; }
    public string? Error { get; private set; }

    /// <summary>Kirim pertanyaan baru. Kembalikan false bila tidak siap / sedang streaming.</summary>
    public bool Send(TerminalSession session, string text)
    {
        text = text.Trim();
        if (IsStreaming || text.Length == 0) return false;
        var cfg = App.Model.AiConfig;
        if (!cfg.HasKey || string.IsNullOrWhiteSpace(cfg.Model))
        {
            Error = L.T("Atur penyedia AI dulu di halaman Akun.");
            Raise();
            return false;
        }

        var history = new List<ChatMessage>(_entries.Count + 1);
        foreach (var e in _entries) history.Add(new ChatMessage(e.Role, e.Text));
        history.Add(new ChatMessage("user", text));
        _entries.Add(new Entry("user", text));
        _entries.Add(new Entry("assistant", ""));
        Draft = "";
        var gen = ++_generation;
        Error = null;
        IsStreaming = true;
        Raise();

        string? context = null;
        if (IncludeContext)
        {
            var ctx = session.PrepareAiContext();
            if (ctx.Text.Length > 0) context = ctx.Text;
        }

        var sink = new AiChatSink(_dq, delta => Append(gen, delta));
        _sink = sink;
        _ = RunAsync(history, context, sink, gen);
        return true;
    }

    private async Task RunAsync(List<ChatMessage> history, string? context, AiChatSink sink, int gen)
    {
        try
        {
            var full = await ZtermCoreMethods.AiChatStream(App.Model.RequireVault(), history.ToArray(), context, sink);
            _dq.TryEnqueue(() => Finish(gen, null, full));
        }
        catch (Exception e)
        {
            var message = sink.Cancelled ? null : Errors.Text(e);
            _dq.TryEnqueue(() => Finish(gen, message, null));
        }
    }

    public void Stop()
    {
        if (!IsStreaming) return;
        _generation++;
        _sink?.Cancel();
        _sink = null;
        IsStreaming = false;
        Raise();
    }

    public void Clear()
    {
        _generation++;
        _sink?.Cancel();
        _sink = null;
        IsStreaming = false;
        Error = null;
        Draft = "";
        _entries.Clear();
        Raise();
    }

    private void Append(int gen, string delta)
    {
        if (gen != _generation || !IsStreaming || _entries.Count == 0) return;
        var last = _entries[^1];
        if (last.Role != "assistant") return;
        _entries[^1] = last with { Text = last.Text + delta };
        Raise();
    }

    private void Finish(int gen, string? error, string? full)
    {
        if (gen != _generation) return;
        _sink = null;
        IsStreaming = false;
        if (!string.IsNullOrEmpty(full) && _entries.Count > 0 && _entries[^1].Role == "assistant")
            _entries[^1] = _entries[^1] with { Text = full };
        if (error != null)
        {
            Error = error;
            // Jangan sisakan gelembung asisten kosong saat permintaan gagal.
            if (_entries.Count > 0 && _entries[^1] is { Role: "assistant", Text.Length: 0 })
                _entries.RemoveAt(_entries.Count - 1);
        }
        Raise();
    }

    private void Raise() => Changed?.Invoke();
}
