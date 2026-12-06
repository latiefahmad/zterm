using System;
using System.Collections.Generic;
using System.Linq;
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
/// Satu percakapan AI untuk satu tab terminal. Isi chat tampil dari memori,
/// sedangkan arsip terenkripsi disimpan ke Google Drive setelah tiap jawaban.
/// Kunci API tetap di core; kelas ini hanya mengirim pesan dan menerima teks.
/// </summary>
internal sealed class AiChat
{
    internal sealed record Entry(string Role, string Text);
    private sealed record Pending(ChatConversation Conversation, string? FileId);

    private static readonly List<WeakReference<AiChat>> Instances = [];

    private readonly List<Entry> _entries = [];
    private readonly List<Pending> _pending = [];
    private readonly HashSet<string> _deleted = [];
    private readonly DispatcherQueue _dq;
    private readonly string _source;
    private AiChatSink? _sink;
    private int _generation;

    private ChatConversation? _conversation;
    private string? _fileId;
    private bool _saving;
    private bool _backoff;
    private bool _disposed;
    private string? _saveError;
    private DispatcherQueueTimer? _retry;

    public AiChat(DispatcherQueue dq, string source)
    {
        _dq = dq;
        _source = string.IsNullOrWhiteSpace(source) ? "Zterm" : source.Trim();
        lock (Instances) Instances.Add(new WeakReference<AiChat>(this));
    }

    public event Action? Changed;

    public IReadOnlyList<Entry> Entries => _entries;
    public bool IncludeContext { get; set; } = true;
    public string Draft { get; set; } = "";
    public bool IsStreaming { get; private set; }
    public string? Error { get; private set; }

    /// <summary>ID arsip percakapan aktif, null bila belum ada pesan yang disimpan.</summary>
    public string? ConversationId => _conversation?.Id;
    public bool IsSaving => _saving;
    public string? SaveError => _saveError;
    public bool HasPendingSave => _pending.Count > 0 || _saving;

    /// <summary>Semua tab (termasuk yang sudah ditutup) masih punya jawaban/arsip yang belum terunggah.</summary>
    internal static bool AnyUnsaved
    {
        get
        {
            lock (Instances)
                return Instances.Any(w => w.TryGetTarget(out var c) && !c._disposed && (c.IsStreaming || c.HasPendingSave));
        }
    }

    /// <summary>Hentikan semua jawaban yang berjalan; isi parsial tetap disimpan.</summary>
    internal static void StopStreamingAll() => ForEach(c => { if (c.IsStreaming) c.Stop(); });

    /// <summary>Coba lagi semua antrean simpan (mis. setelah login Google).</summary>
    internal static void RetryAllSaves() => ForEach(c => c.RetrySave());

    /// <summary>Arsip dihapus: buang antrean simpan dan lepaskan percakapan aktif dari arsip itu.</summary>
    internal static void ForgetArchive(string conversationId) => ForEach(c => c.ForgetArchiveCore(conversationId));

    /// <summary>Vault terkunci: hentikan semua timer, termasuk tab yang sudah ditutup.</summary>
    internal static void ShutdownAll() => ForEach(c => c.Shutdown());

    private static void ForEach(Action<AiChat> action)
    {
        AiChat[] all;
        lock (Instances)
        {
            all = Instances.Select(w => w.TryGetTarget(out var c) ? c : null).OfType<AiChat>().ToArray();
            Instances.RemoveAll(w => !w.TryGetTarget(out _));
        }
        foreach (var c in all) action(c);
    }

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

    /// <summary>Hentikan jawaban yang sedang berjalan; isi parsial tetap disimpan.</summary>
    public void Stop()
    {
        if (!IsStreaming) return;
        _generation++;
        _sink?.Cancel();
        _sink = null;
        IsStreaming = false;
        DropEmptyAssistant();
        Persist();
        Raise();
    }

    /// <summary>Mulai percakapan baru. Arsip lama tetap ada di riwayat sampai dihapus manual.</summary>
    public void Clear()
    {
        if (IsStreaming) Stop();
        else Persist();

        _generation++;
        _sink?.Cancel();
        _sink = null;
        IsStreaming = false;
        Error = null;
        Draft = "";
        _entries.Clear();
        _conversation = null;
        _fileId = null;
        _saveError = null;
        _backoff = false;
        _retry?.Stop();
        Raise();
    }

    /// <summary>Pakai percakapan hasil fork dari riwayat sebagai percakapan aktif.</summary>
    public void Adopt(ChatConversation conversation, string? fileId = null)
    {
        if (IsStreaming) Stop();
        else Persist();

        _generation++;
        _sink?.Cancel();
        _sink = null;
        IsStreaming = false;
        Error = null;
        Draft = "";
        _conversation = conversation;
        _fileId = fileId;
        _entries.Clear();
        foreach (var m in conversation.Messages)
        {
            if (m.Content.Length == 0) continue;
            if (m.Role is not ("user" or "assistant")) continue;
            _entries.Add(new Entry(m.Role, m.Content));
        }
        _saveError = null;
        _backoff = false;
        _retry?.Stop();
        Raise();
        if (conversation.Messages.Length > 0) Persist();
    }

    /// <summary>Coba lagi simpan tanpa menunggu timer (mis. setelah login Google).</summary>
    public void RetrySave()
    {
        if (_disposed || _pending.Count == 0) return;
        _backoff = false;
        _retry?.Stop();
        _ = SaveLoopAsync();
    }

    /// <summary>Sesi ditutup / vault terkunci: hentikan timer tanpa menghapus arsip.</summary>
    public void Shutdown()
    {
        _disposed = true;
        _retry?.Stop();
        _generation++;
        _sink?.Cancel();
        _sink = null;
        IsStreaming = false;
    }

    private void ForgetArchiveCore(string conversationId)
    {
        _deleted.Add(conversationId);
        _pending.RemoveAll(p => p.Conversation.Id == conversationId);
        if (_conversation?.Id == conversationId)
        {
            _conversation = null;
            _fileId = null;
        }
        _saveError = null;
        _backoff = false;
        if (_pending.Count == 0) _retry?.Stop();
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
        if (error != null) Error = error;
        DropEmptyAssistant();
        Persist();
        Raise();
    }

    private void DropEmptyAssistant()
    {
        if (_entries.Count > 0 && _entries[^1] is { Role: "assistant", Text.Length: 0 })
            _entries.RemoveAt(_entries.Count - 1);
    }

    /// <summary>Salin isi chat ke model arsip lalu antrekan simpan.</summary>
    private void Persist()
    {
        if (_disposed) return;
        if (App.Model.Chats is not { } archive) return;
        if (_entries.Count == 0) return;

        _conversation ??= archive.NewConversation(_source);
        var messages = new List<ChatMessage>(_entries.Count);
        foreach (var e in _entries)
        {
            if (e.Text.Length == 0) continue;
            messages.Add(new ChatMessage(e.Role, e.Text));
        }
        if (messages.Count == 0) return;

        if (string.IsNullOrWhiteSpace(_conversation.Title))
        {
            var first = _entries.FirstOrDefault(e => e.Role == "user" && e.Text.Length > 0);
            if (first != null)
                _conversation = _conversation with { Title = ZtermCoreMethods.ChatTitle(first.Text) };
        }
        _conversation = _conversation with { Messages = messages.ToArray() };
        Enqueue(_conversation);
        _ = SaveLoopAsync();
    }

    /// <summary>Antrekan snapshot terbaru; snapshot lama untuk percakapan yang sama diganti.</summary>
    private void Enqueue(ChatConversation conversation)
    {
        if (_deleted.Contains(conversation.Id)) return;
        var index = _pending.FindIndex(p => p.Conversation.Id == conversation.Id);
        var fileId = index >= 0 ? _pending[index].FileId ?? _fileId : _fileId;
        var item = new Pending(conversation, fileId);
        if (index >= 0) _pending[index] = item;
        else _pending.Add(item);
        _backoff = false;
        _retry?.Stop();
    }

    private async Task SaveLoopAsync()
    {
        if (_disposed || _saving || _pending.Count == 0) return;
        if (App.Model.Chats is not { } archive)
        {
            _saveError = L.T("Vault terkunci");
            _backoff = true;
            ScheduleRetry();
            Raise();
            return;
        }

        _saving = true;
        Raise();
        try
        {
            while (!_disposed && _pending.Count > 0)
            {
                var item = _pending[0];
                _pending.RemoveAt(0);
                var conversation = item.Conversation;
                if (conversation.Messages.Length == 0) continue;
                try
                {
                    var token = await AppModel.ChatToken();
                    if (_disposed) break;
                    var result = await archive.Save(token, conversation, item.FileId);
                    if (_disposed) break;
                    if (result.Deleted)
                    {
                        ForgetArchiveCore(conversation.Id);
                        continue;
                    }
                    if (_conversation?.Id == conversation.Id) _fileId = result.Entry.FileId;
                    UpdateQueuedFileId(conversation.Id, result.Entry.FileId);
                    if (!string.IsNullOrEmpty(result.IndexError))
                    {
                        _saveError = result.IndexError;
                        _backoff = true;
                        if (!_pending.Any(p => p.Conversation.Id == conversation.Id))
                            _pending.Insert(0, new Pending(conversation, result.Entry.FileId));
                        ScheduleRetry();
                        break;
                    }
                    _saveError = null;
                    _backoff = false;
                    _retry?.Stop();
                }
                catch (Exception e)
                {
                    if (_disposed) break;
                    if (_deleted.Contains(conversation.Id)) continue;
                    _saveError = Errors.Text(e);
                    _backoff = true;
                    // Snapshot yang lebih baru untuk percakapan ini sudah berisi semua pesan.
                    if (!_pending.Any(p => p.Conversation.Id == conversation.Id))
                        _pending.Insert(0, item);
                    ScheduleRetry();
                    break;
                }
            }
        }
        finally
        {
            _saving = false;
            Raise();
            if (_pending.Count > 0 && !_backoff && !_disposed) _ = SaveLoopAsync();
        }
    }

    private void UpdateQueuedFileId(string conversationId, string fileId)
    {
        for (int i = 0; i < _pending.Count; i++)
            if (_pending[i].Conversation.Id == conversationId)
                _pending[i] = _pending[i] with { FileId = fileId };
    }

    private void ScheduleRetry()
    {
        if (_disposed) return;
        _retry ??= CreateRetryTimer();
        _retry.Stop();
        _retry.Start();
    }

    private DispatcherQueueTimer CreateRetryTimer()
    {
        var timer = _dq.CreateTimer();
        timer.Interval = TimeSpan.FromSeconds(30);
        timer.IsRepeating = false;
        timer.Tick += (_, _) =>
        {
            timer.Stop();
            _backoff = false;
            _ = SaveLoopAsync();
        };
        return timer;
    }

    private void Raise() => Changed?.Invoke();
}
