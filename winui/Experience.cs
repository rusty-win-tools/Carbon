using System.Text.Json;
using Microsoft.UI;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.ApplicationModel.DataTransfer;
using Windows.Foundation;
using Windows.Storage.Pickers;
using Windows.Storage.Streams;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private enum Station { Arrange, Match, Review, Layers, Export }
    private readonly ProgressBar carbonProgress = new() { IsIndeterminate = true, Width = 86, VerticalAlignment = VerticalAlignment.Center };
    private readonly TextBlock batchProgress = Caption("");
    private Grid progressRow = new();
    private Button cancelBatch = new();
    private bool stopBatch;
    private readonly Grid workspace = new();
    private Grid panes = new();
    private readonly Panel fileActions = RustyUi.Toolbar();
    private readonly ScrollViewer welcome = new() { HorizontalContentAlignment = HorizontalAlignment.Stretch, VerticalContentAlignment = VerticalAlignment.Center };
    private Border? unsaved;
    private readonly Grid preview = new();
    private readonly Image picture = new() { Stretch = Stretch.Uniform };
    private readonly Canvas pins = new() { Background = new SolidColorBrush(Colors.Transparent) };
    private readonly StackPanel inspector = new() { Spacing = 10 };
    private readonly ContentControl top = new() { HorizontalContentAlignment = HorizontalAlignment.Stretch };
    private readonly ScrollViewer scroll = new() { Padding = new Thickness(14, 12, 18, 12), HorizontalContentAlignment = HorizontalAlignment.Stretch };
    private Grid? slot;
    private Station station;
    private JsonElement state;
    private BitmapImage? raster;
    private bool busy, modified;
    private int? selectedNote;
    private int selectedLayer;
    private string newName = "Reviewed copy";
    private Action<double, double>? imageClick;
    private Action? redrawPins;
    private Action? cancelPinPlacement;

    private bool LoadedPdf => state.ValueKind == JsonValueKind.Object && state.GetProperty("sources").GetInt32() > 0;
    private JsonElement Pages => state.GetProperty("pages");
    private int PageIndex => state.GetProperty("index").GetInt32();
    private int Count => Pages.GetArrayLength();
    private string ViewKind => state.GetProperty("view").GetString() ?? "page";
    private JsonElement Draft => state.GetProperty("draft");
    private bool Matching => LoadedPdf && Draft.ValueKind == JsonValueKind.Object;
    private int ActivePhoto => Matching ? Draft.GetProperty("index").GetInt32() : -1;
    private JsonElement Layers => state.GetProperty("layers");
    private int SavedLayers => state.GetProperty("existing").GetInt32();
    private int PhotoCount => LoadedPdf ? Layers.GetArrayLength() - SavedLayers : 0;
    private JsonElement Photo(int index) => Layers[SavedLayers + index];
    private int Waiting => !LoadedPdf && state.ValueKind == JsonValueKind.Object ? state.GetProperty("waiting").GetArrayLength() : 0;
    private bool Unapplied => noteDrafts.Count > 0 || adjustments.Count > 0;

    private static StackPanel Strip(params UIElement[] elements)
    {
        var row = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        foreach (var element in elements) row.Children.Add(element);
        return row;
    }

    private static TextBlock Explain(string text)
    {
        var hint = Caption(text);
        hint.TextWrapping = TextWrapping.Wrap;
        hint.TextTrimming = TextTrimming.None;
        return hint;
    }

    private static Border Summary(params (string Label, string Value)[] rows)
    {
        var panel = new StackPanel { Spacing = 6 };
        foreach (var (label, value) in rows)
            panel.Children.Add(RustyUi.Cells((RustyUi.Cell(label, muted: true), 1.6), (RustyUi.Cell(value, numeric: true), 1)));
        return RustyUi.Inset(panel);
    }

    private void Add(params UIElement[] controls)
    {
        foreach (var control in controls) inspector.Children.Add(control);
    }

    private void BuildPages()
    {
        CanClosePreviewAsync = async () => !busy && await CanReplaceAsync();
        ReceivePathsAsync = paths =>
        {
            if (busy) throw new InvalidOperationException("Wait for the current task before adding files.");
            return RunAsync(() => ImportAsync(paths, true));
        };
        Root.AllowDrop = true;
        Root.DragOver += (_, args) =>
        {
            if (!args.DataView.Contains(StandardDataFormats.StorageItems)) return;
            args.AcceptedOperation = busy ? DataPackageOperation.None : DataPackageOperation.Copy;
            args.Handled = true;
        };
        Root.Drop += async (_, args) =>
        {
            if (!args.DataView.Contains(StandardDataFormats.StorageItems)) return;
            args.Handled = true;
            var deferral = args.GetDeferral();
            try
            {
                await GuardAsync(async () =>
                {
                    var items = await args.DataView.GetStorageItemsAsync();
                    await ReceivePathsAsync(items.Select(p => p.Path).ToArray());
                });
            }
            finally { deferral.Complete(); }
        };
        cancelBatch = ActionButton("Stop matching", () =>
        {
            stopBatch = true;
            batchProgress.Text = "Stopping after this photo…";
            return Task.CompletedTask;
        });
        AutomationProperties.SetName(carbonProgress, "Processing pages and photos");
        progressRow = Row(carbonProgress, batchProgress, cancelBatch);
        progressRow.Visibility = cancelBatch.Visibility = Visibility.Collapsed;
        workspace.RowDefinitions.Add(new() { Height = GridLength.Auto });
        workspace.RowDefinitions.Add(new() { Height = GridLength.Auto });
        workspace.RowDefinitions.Add(new());
        top.Margin = new Thickness(0, 0, 0, 10);
        Grid.SetRow(progressRow, 1);
        progressRow.Margin = new Thickness(0, 0, 0, 8);
        preview.Children.Add(picture);
        preview.Children.Add(pins);
        preview.SizeChanged += (_, _) => redrawPins?.Invoke();
        AutomationProperties.SetName(preview, "Page preview with comments and visible layers");
        pins.Tapped += (_, args) =>
        {
            if (busy || imageClick == null || raster == null) return;
            var bounds = PictureBounds();
            var point = args.GetPosition(pins);
            if (bounds.Width > 0 && bounds.Height > 0 && bounds.Contains(point))
                imageClick((point.X - bounds.Left) / bounds.Width, (point.Y - bounds.Top) / bounds.Height);
        };
        ConfigureCanvas();
        var canvas = RustyUi.Inset(viewport);
        canvas.Padding = new Thickness(6);
        scroll.Content = inspector;
        var controls = Card(scroll);
        controls.Padding = new Thickness(0);
        const double split = 682;
        panes = RustyUi.Pair(canvas, controls, split, 1.8);
        // Keep the two scroll viewers independently bounded at every zoom level.
        panes.RowDefinitions[0].Height = new GridLength(1, GridUnitType.Star);
        panes.RowDefinitions[1].Height = new GridLength(0);
        panes.SizeChanged += (_, args) =>
        {
            bool stacked = args.NewSize.Width < split;
            panes.ColumnDefinitions[1].MinWidth = stacked ? 0 : 320;
            panes.ColumnDefinitions[1].MaxWidth = stacked ? double.PositiveInfinity : 420;
            panes.RowDefinitions[1].Height = stacked ? new GridLength(.85, GridUnitType.Star) : new GridLength(0);
        };
        Grid.SetRow(panes, 2);
        Grid.SetRow(welcome, 2);
        workspace.Children.Add(top);
        workspace.Children.Add(progressRow);
        workspace.Children.Add(panes);
        workspace.Children.Add(welcome);
        fileActions.Children.Add(ActionButton("Open PDFs…", () => ChoosePdfsAsync(false)));
        fileActions.Children.Add(ActionButton("Add PDFs…", () => ChoosePdfsAsync(true)));
        fileActions.Children.Add(ActionButton("Add photos…", AddPhotoAsync));

        void Register(Station mode, string label, string glyph)
        {
            var target = new Grid();
            AddPage(label, glyph, target, async () =>
            {
                slot?.Children.Clear();
                slot = target;
                slot.Children.Add(workspace);
                station = mode;
                scroll.ChangeView(null, 0, null);
                if (!busy) await RunAsync(() => Task.CompletedTask);
            }, fileActions);
        }
        Register(Station.Arrange, "Arrange pages", "\uE8A5");
        Register(Station.Match, "Match & refine", "\uE91B");
        Register(Station.Review, "Page review", "\uE90A");
        Register(Station.Layers, "Layers", "\uE81E");
        Register(Station.Export, "Save a copy", "\uE792");
        AddAccelerator(VirtualKey.O, VirtualKeyModifiers.Control, async () => await GuardAsync(() => ChoosePdfsAsync(false)));
        AddAccelerator(VirtualKey.M, VirtualKeyModifiers.Control, async () => await GuardAsync(() => ChoosePdfsAsync(true)));
        AddAccelerator(VirtualKey.I, VirtualKeyModifiers.Control, async () => await GuardAsync(AddPhotoAsync));
        AddAccelerator(VirtualKey.S, VirtualKeyModifiers.Control, () => GoTo((int)Station.Export));
        Root.KeyDown += ReviewKeyDown;
    }

    private async Task RunAsync(Func<Task> work)
    {
        if (busy) return;
        busy = true;
        progressRow.Visibility = Visibility.Visible;
        batchProgress.Text = "Preparing preview…";
        top.IsEnabled = scroll.IsEnabled = welcome.IsEnabled = false;
        viewport.IsHitTestVisible = false;
        try
        {
            await work();
            if (LoadedPdf && (station == Station.Match && Matching) != (ViewKind != "page"))
            {
                string view = station == Station.Match && Matching ? "overlay" : "page";
                await ReceiveAsync(new { op = "preview", view });
            }
            RenderWorkspace();
        }
        finally
        {
            top.IsEnabled = scroll.IsEnabled = welcome.IsEnabled = true;
            viewport.IsHitTestVisible = true;
            progressRow.Visibility = cancelBatch.Visibility = Visibility.Collapsed;
            busy = false;
        }
    }

    private async Task ReceiveAsync(object request)
    {
        var result = await CallAsync(request);
        var next = result.GetProperty("state").Clone();
        var image = result.GetProperty("image");
        var bitmap = image.ValueKind == JsonValueKind.String ? await DecodeAsync(image) : null;
        if (!LoadedPdf || next.GetProperty("index").GetInt32() != PageIndex ||
            next.GetProperty("sourcePage").GetInt32() != state.GetProperty("sourcePage").GetInt32()) selectedNote = null;
        if (ActivePhoto != (next.GetProperty("draft").ValueKind == JsonValueKind.Object ? next.GetProperty("draft").GetProperty("index").GetInt32() : -1)
            || !LoadedPdf || next.GetProperty("index").GetInt32() != PageIndex) zoom = 1;
        raster = bitmap;
        state = next;
    }

    private static async Task<BitmapImage> DecodeAsync(JsonElement png)
    {
        using var stream = new InMemoryRandomAccessStream();
        using (var writer = new DataWriter(stream))
        {
            writer.WriteBytes(png.GetBytesFromBase64());
            await writer.StoreAsync();
            writer.DetachStream();
        }
        stream.Seek(0);
        var image = new BitmapImage();
        await image.SetSourceAsync(stream);
        return image;
    }

    private Task EditAsync(object request, bool change = true, Station? after = null) => RunAsync(async () =>
    {
        await ReceiveAsync(request);
        modified |= change;
        if (after.HasValue) GoTo((int)after.Value);
    });

    private Task JumpAsync(int index) => EditAsync(new { op = "page", index }, false);

    private async Task<bool> CanReplaceAsync() => !modified && Waiting == 0 && !Unapplied || await ConfirmAsync(
        "Discard this session?", "Unsaved page order, comments, queued photos and layer adjustments will be lost.", "Discard");

    private Task ChoosePdfsAsync(bool append) => RunAsync(async () =>
    {
        var picker = new FileOpenPicker();
        WinRT.Interop.InitializeWithWindow.Initialize(picker, Hwnd);
        picker.FileTypeFilter.Add(".pdf");
        var files = await picker.PickMultipleFilesAsync();
        if (files.Count == 0) return;
        await ImportAsync(files.Select(f => f.Path).ToArray(), append);
    });

    private async Task ImportAsync(string[] paths, bool append)
    {
        if (paths.Length == 0) throw new InvalidOperationException("Choose a PDF or photo.");
        string? pdf = paths.FirstOrDefault(p => string.Equals(Path.GetExtension(p), ".pdf", StringComparison.OrdinalIgnoreCase));
        bool replace = pdf != null && !append && LoadedPdf;
        if (replace && !await CanReplaceAsync()) return;
        bool fresh = !LoadedPdf || replace;
        int before = PhotoCount;
        batchProgress.Text = "Checking files and preparing the batch…";
        await ReceiveAsync(new { op = "import", paths, append });
        if (fresh && LoadedPdf)
        {
            selectedNote = null;
            selectedLayer = 0;
            adjustments.Clear();
            noteDrafts.Clear();
            zoom = 1;
            newName = Path.GetFileNameWithoutExtension(pdf) + " - reviewed";
            modified = PhotoCount > 0 || state.GetProperty("sources").GetInt32() > 1;
        }
        else modified = true;
        bool showBatch = !LoadedPdf || PhotoCount > (fresh ? 0 : before);
        if (showBatch && LoadedPdf) selectedLayer = SavedLayers + (fresh ? 0 : before);
        GoTo((int)(showBatch ? Station.Layers : Station.Arrange));
    }

    private Task AddPhotoAsync() => RunAsync(async () =>
    {
        var picker = new FileOpenPicker();
        WinRT.Interop.InitializeWithWindow.Initialize(picker, Hwnd);
        foreach (var extension in new[] { ".jpg", ".jpeg", ".png", ".bmp", ".webp", ".tif", ".tiff" })
            picker.FileTypeFilter.Add(extension);
        var files = await picker.PickMultipleFilesAsync();
        if (files.Count > 0) await ImportAsync(files.Select(f => f.Path).ToArray(), true);
    });

    private Task CloseBookAsync() => RunAsync(async () =>
    {
        if (!await CanReplaceAsync()) return;
        await CallAsync(new { op = "close" });
        state = default;
        raster = null;
        modified = false;
        newName = "Reviewed copy";
        selectedNote = null;
        adjustments.Clear();
        noteDrafts.Clear();
        zoom = 1;
    });

    private Rect PictureBounds()
    {
        if (raster == null) return new Rect();
        var scale = Math.Min(preview.ActualWidth / raster.PixelWidth, preview.ActualHeight / raster.PixelHeight);
        var width = raster.PixelWidth * scale;
        var height = raster.PixelHeight * scale;
        return new Rect((preview.ActualWidth - width) / 2, (preview.ActualHeight - height) / 2, width, height);
    }

    private void Pin(double x, double y, string label, bool active = false, string? comment = null)
    {
        var bounds = PictureBounds();
        var marker = new Border
        {
            CornerRadius = new CornerRadius(12), Width = 26, Height = 26, IsHitTestVisible = comment != null,
            Background = new SolidColorBrush(active ? Colors.DodgerBlue : Colors.Gold),
            Child = new TextBlock { Text = label, Foreground = new SolidColorBrush(Colors.Black), FontSize = 11,
                VerticalAlignment = VerticalAlignment.Center, HorizontalAlignment = HorizontalAlignment.Center }
        };
        if (comment != null)
        {
            AutomationProperties.SetName(marker, $"Pin {label}: {comment}");
            ToolTipService.SetToolTip(marker, comment);
        }
        Canvas.SetLeft(marker, bounds.Left + x * bounds.Width - 13);
        Canvas.SetTop(marker, bounds.Top + y * bounds.Height - 13);
        pins.Children.Add(marker);
    }

    private void ShowWelcome()
    {
        var open = ActionButton("Open PDFs…", () => ChoosePdfsAsync(false), true);
        var photos = ActionButton("Add photos…", AddPhotoAsync);
        ToolTipService.SetToolTip(open, "Open original PDFs (Ctrl+O)");
        ToolTipService.SetToolTip(photos, "Add pictures of marked sheets (Ctrl+I)");
        var actions = RustyUi.Toolbar(open, photos);
        actions.HorizontalAlignment = HorizontalAlignment.Center;
        var hint = Explain("Up to 500 pages, 128 MiB and 32 photos. Signed or encrypted PDFs aren’t supported. Sessions stay in memory on this PC.");
        hint.TextAlignment = TextAlignment.Center;
        var prompt = new StackPanel
        {
            MaxWidth = 466, Spacing = 14, VerticalAlignment = VerticalAlignment.Center,
            Children =
            {
                RustyUi.Empty("\uEA90", Waiting > 0 ? "Choose the original PDFs" : "Drop PDFs or photos here",
                    Waiting > 0 ? "Open the printed source so you can match the queued photos to their pages." :
                    "Combine pages, pin comments or transfer handwriting from photos of marked sheets. You can add photos first."),
                actions, hint
            }
        };
        if (Waiting == 0)
        {
            welcome.Content = prompt;
            return;
        }
        var waiting = new ListView { MaxHeight = 290, ItemContainerStyle = StyleFor("ResultItem") };
        AutomationProperties.SetName(waiting, "Photos waiting for the original PDF");
        foreach (var item in state.GetProperty("waiting").EnumerateArray())
        {
            var name = item.GetString() ?? "";
            var entry = RustyUi.Cells((RustyUi.Cell(name), 5), (RustyUi.Cell($"{waiting.Items.Count + 1}", numeric: true), 1));
            AutomationProperties.SetName(entry, name);
            waiting.Items.Add(entry);
        }
        var remove = ActionButton("Remove selected…", () => RemovePhotoAsync(waiting.SelectedIndex));
        remove.IsEnabled = false;
        waiting.SelectionChanged += (_, _) => remove.IsEnabled = waiting.SelectedIndex >= 0;
        var queue = Card(new StackPanel
        {
            Spacing = 10,
            Children = { Row(Heading("Waiting photos"), new Grid(), RustyUi.Badge($"{Waiting} / 32")), waiting,
                RustyUi.Toolbar(remove, ActionButton("Clear queue…", CloseBookAsync)) }
        });
        var pair = RustyUi.Pair(prompt, queue, 720);
        pair.MaxWidth = 950;
        welcome.Content = pair;
    }

    private void UpdateBadge()
    {
        if (unsaved != null) unsaved.Visibility = ShowIf(modified || Unapplied);
    }

    private void ViewToolbar(FrameworkElement navigation, string title)
    {
        var caption = RustyUi.Cell(title);
        caption.IsTextSelectionEnabled = true;
        unsaved = RustyUi.Badge("Unsaved");
        UpdateBadge();
        var document = RustyUi.Cells((caption, 1), (unsaved, 1));
        document.ColumnDefinitions[1].Width = GridLength.Auto;
        var controls = RustyUi.Toolbar(navigation, ZoomControls(), ActionButton("Close PDFs", CloseBookAsync));
        controls.HorizontalAlignment = HorizontalAlignment.Right;
        top.Content = RustyUi.Pair(document, controls, 712, .45);
    }

    private void RenderWorkspace(bool placeNote = false)
    {
        inspector.Children.Clear();
        pins.Children.Clear();
        imageClick = null;
        cornerAt = null;
        moveCorner = null;
        applyPlacement = null;
        redrawPins = null;
        cancelPinPlacement = null;
        picture.Source = raster;
        SizePreview();
        fileActions.Visibility = top.Visibility = panes.Visibility = ShowIf(LoadedPdf);
        welcome.Visibility = ShowIf(!LoadedPdf);
        if (!LoadedPdf)
        {
            top.Content = null;
            unsaved = null;
            ShowWelcome();
            return;
        }
        welcome.Content = null;
        if (station == Station.Match && Matching)
        {
            BuildMatch();
            return;
        }
        var back = IconButton("\uE76B", "Previous page (Page Up)");
        var next = IconButton("\uE76C", "Next page (Page Down)");
        back.IsEnabled = PageIndex > 0;
        next.IsEnabled = PageIndex + 1 < Count;
        back.Click += async (_, _) => await GuardAsync(() => JumpAsync(PageIndex - 1));
        next.Click += async (_, _) => await GuardAsync(() => JumpAsync(PageIndex + 1));
        var position = RustyUi.Cell($"{PageIndex + 1} / {Count}", numeric: true);
        AutomationProperties.SetName(position, $"Output page {PageIndex + 1} of {Count}");
        ViewToolbar(Strip(back, position, next), Pages[PageIndex].GetString() ?? "");
        redrawPins = () =>
        {
            pins.Children.Clear();
            int id = 0;
            foreach (var note in state.GetProperty("notes").EnumerateArray())
            {
                if (note.GetProperty("page").GetInt32() == PageIndex)
                    Pin(note.GetProperty("x").GetDouble(), note.GetProperty("y").GetDouble(), (id + 1).ToString(),
                        id == selectedNote, note.GetProperty("text").GetString());
                id++;
            }
        };
        redrawPins();
        switch (station)
        {
            case Station.Arrange: BuildOrder(); break;
            case Station.Match:
                if (PhotoCount > 0) BuildBatch();
                else Add(RustyUi.Empty("\uE91B", "Match a marked sheet", "Use a photo of one flat page with even light and all four edges visible."),
                    ActionButton("Choose photos…", AddPhotoAsync, true), Explain("Queue up to 32 photos. Match the batch, then inspect or omit each flagged layer."));
                break;
            case Station.Review: BuildComments(placeNote); break;
            case Station.Layers: BuildLayers(); break;
            case Station.Export: BuildCopy(); break;
        }
    }

    private void BuildOrder()
    {
        var pages = OrderList();
        var target = new NumberBox { Header = "Output position", Value = PageIndex + 1, Minimum = 1, Maximum = Count, MinWidth = 0 };
        var move = ActionButton("Move here", () => MovePageAsync(PageIndex, (int)target.Value - 1));
        move.VerticalAlignment = VerticalAlignment.Bottom;
        var position = RustyUi.Cells((target, 1), (move, 1));
        position.ColumnDefinitions[1].Width = GridLength.Auto;
        var earlier = ActionButton("Earlier", () => MovePageAsync(PageIndex, PageIndex - 1));
        var later = ActionButton("Later", () => MovePageAsync(PageIndex, PageIndex + 1));
        earlier.IsEnabled = PageIndex > 0;
        later.IsEnabled = PageIndex + 1 < Count;
        var sources = state.GetProperty("sources").GetInt32();
        Add(Row(Heading("Output order"), new Grid(), RustyUi.Badge(sources == 1 ? "1 PDF" : $"{sources} PDFs")), pages,
            RustyUi.Toolbar(earlier, later), position,
            ActionButton("Review this page", () => { GoTo((int)Station.Review); return Task.CompletedTask; }, true),
            Explain("Drag thumbnails or use Ctrl+Left / Right to reorder. Comments, layers and source labels stay with their pages."));
    }

    private sealed record NoteEdit(string Text, double X, double Y);
    private readonly Dictionary<(int Page, int? Index), NoteEdit> noteDrafts = [];

    private void BuildComments(bool placing)
    {
        var notes = state.GetProperty("notes");
        var list = notes.EnumerateArray().Select((n, i) => (n, i)).Where(v => v.n.GetProperty("page").GetInt32() == PageIndex).ToArray();
        int sourcePage = state.GetProperty("sourcePage").GetInt32();
        var key = (sourcePage, selectedNote);
        var select = new ComboBox
        {
            Header = "Session comments on this page", HorizontalAlignment = HorizontalAlignment.Stretch,
            ItemsSource = new[] { noteDrafts.ContainsKey((sourcePage, null)) ? "New comment •" : "New comment" }
                .Concat(list.Select(p => $"{p.i + 1} · {p.n.GetProperty("text")}")).ToArray(),
            SelectedIndex = Array.FindIndex(list, p => p.i == selectedNote) + 1
        };
        select.SelectionChanged += (_, _) =>
        {
            if (select.SelectedIndex < 0) return;
            selectedNote = select.SelectedIndex == 0 ? null : list[select.SelectedIndex - 1].i;
            RenderWorkspace();
        };
        var text = new TextBox { Header = "Comment", PlaceholderText = "Type a note for this pin", MaxLength = 4000,
            AcceptsReturn = true, TextWrapping = TextWrapping.Wrap, MinHeight = 110, MaxHeight = 220 };
        var x = new NumberBox { Header = "Left (%)", Minimum = 0, Maximum = 100, MinWidth = 0, Value = 50 };
        var y = new NumberBox { Header = "Top (%)", Minimum = 0, Maximum = 100, MinWidth = 0, Value = 50 };
        if (selectedNote is int id && id < notes.GetArrayLength())
        {
            text.Text = notes[id].GetProperty("text").GetString() ?? "";
            x.Value = 100 * notes[id].GetProperty("x").GetDouble();
            y.Value = 100 * notes[id].GetProperty("y").GetDouble();
        }
        NoteEdit Input() => new(text.Text.ReplaceLineEndings("\n"), x.Value, y.Value);
        var original = Input();
        if (noteDrafts.TryGetValue(key, out var draft))
        {
            text.Text = draft.Text;
            x.Value = draft.X;
            y.Value = draft.Y;
        }
        bool newPin = selectedNote == null && noteDrafts.ContainsKey(key);
        void TrackDraft()
        {
            var current = Input();
            if (newPin || current != original) noteDrafts[key] = current;
            else noteDrafts.Remove(key);
            UpdateBadge();
        }
        text.TextChanged += (_, _) =>
        {
            if (busy) return;
            TrackDraft();
            redrawPins?.Invoke();
        };
        var existingPins = redrawPins;
        redrawPins = () =>
        {
            existingPins?.Invoke();
            if (noteDrafts.ContainsKey(key) && double.IsFinite(x.Value) && double.IsFinite(y.Value))
                Pin(x.Value / 100, y.Value / 100, "+", true);
        };
        var place = RustyUi.Toolbar(ActionButton("Add note", () =>
        {
            selectedNote = null;
            RenderWorkspace(true);
            return Task.CompletedTask;
        }));
        if (selectedNote.HasValue)
            place.Children.Add(ActionButton("Move pin", () => { RenderWorkspace(true); return Task.CompletedTask; }));
        var cancel = ActionButton("Cancel pin (Esc)", () => { cancelPinPlacement?.Invoke(); return Task.CompletedTask; });
        const string hint = "Click a numbered pin to edit it. Add note or Move pin lets you choose a position on the page.";
        var directions = Explain(hint);
        void PlacePin(bool enabled)
        {
            placing = enabled;
            cancelPinPlacement = enabled ? () => PlacePin(false) : null;
            directions.Text = enabled ? "Click the page to position the pin, or press Esc to cancel placement." : hint;
            place.Visibility = ShowIf(!enabled);
            cancel.Visibility = ShowIf(enabled);
        }
        PlacePin(placing);
        imageClick = (u, v) =>
        {
            if (placing)
            {
                newPin = selectedNote == null;
                x.Value = Math.Round(100 * u, 2);
                y.Value = Math.Round(100 * v, 2);
                TrackDraft();
                PlacePin(false);
                redrawPins?.Invoke();
                text.Focus(FocusState.Pointer);
                return;
            }
            var bounds = PictureBounds();
            int hit = Array.FindLastIndex(list, pair =>
                Math.Abs(pair.n.GetProperty("x").GetDouble() - u) * bounds.Width <= 13 &&
                Math.Abs(pair.n.GetProperty("y").GetDouble() - v) * bounds.Height <= 13);
            if (hit >= 0) select.SelectedIndex = hit + 1;
        };
        x.ValueChanged += (_, _) => { TrackDraft(); redrawPins?.Invoke(); };
        y.ValueChanged += (_, _) => { TrackDraft(); redrawPins?.Invoke(); };
        redrawPins();
        var save = ActionButton(selectedNote.HasValue ? "Update pin" : "Pin comment", () => RunAsync(async () =>
        {
            await ReceiveAsync(new { op = "note", index = selectedNote, x = x.Value / 100, y = y.Value / 100,
                text = text.Text.ReplaceLineEndings("\n") });
            modified = true;
            noteDrafts.Remove(key);
        }), true);
        var reset = ActionButton("Reset draft", () =>
        {
            noteDrafts.Remove(key);
            RenderWorkspace();
            return Task.CompletedTask;
        });
        int visible = Layers.EnumerateArray().Count(l => l.GetProperty("page") is { ValueKind: JsonValueKind.Number } p
            && p.GetInt32() == PageIndex && l.GetProperty("mode").GetString() == "Show");
        Add(Row(Heading($"Comments · {list.Length}"), new Grid(), RustyUi.Badge($"{visible} layers shown")),
            select, place, cancel, directions, RustyUi.Cells((x, 1), (y, 1)), text, RustyUi.Toolbar(save, reset),
            Explain("Drafts stay in memory until pinned or reset."));
        if (selectedNote is int index)
            Add(ActionButton("Remove comment", async () =>
            {
                if (!await ConfirmAsync("Remove this pin?", "This removes the comment from your session.", "Remove")) return;
                await RunAsync(async () =>
                {
                    await ReceiveAsync(new { op = "remove_note", index });
                    selectedNote = null;
                    modified = true;
                    noteDrafts.Remove(key);
                    foreach (var pair in noteDrafts.Where(p => p.Key.Index > index).OrderBy(p => p.Key.Index).ToArray())
                    {
                        noteDrafts.Remove(pair.Key);
                        noteDrafts[(pair.Key.Page, pair.Key.Index - 1)] = pair.Value;
                    }
                });
            }));
        Add(Explain("Existing PDF comments are preserved. Read them in your PDF viewer."));
    }

    private void BuildLayers()
    {
        if (Layers.GetArrayLength() == 0)
        {
            Add(RustyUi.Empty("\uE81E", "No handwritten layers", "Add photos of marked sheets or open a PDF that already has Carbon layers."),
                ActionButton("Choose photos…", AddPhotoAsync, true));
            return;
        }
        Add(Row(Heading("Handwritten layers"), new Grid(), RustyUi.Badge($"{Layers.GetArrayLength()}")));
        BuildBatch();
        Add(Explain("Hide embeds the layer switched off. Omit leaves it out of active annotations. Neither option is redaction; previous revisions may still contain the ink."));
    }

    private void BuildCopy()
    {
        Add(Summary(("Output pages", $"{Count}"), ("New comments", $"{state.GetProperty("notes").GetArrayLength()}"),
            ("Tracked layers", $"{Layers.GetArrayLength()}")));
        if (noteDrafts.Count > 0)
        {
            var (page, index) = noteDrafts.Keys.First();
            Add(Explain($"Pin or reset {noteDrafts.Count} comment draft(s) before saving."),
                ActionButton("Review comment", () => RunAsync(async () =>
                {
                    int n = Array.IndexOf(state.GetProperty("order").EnumerateArray().Select(p => p.GetInt32()).ToArray(), page);
                    await ReceiveAsync(new { op = "page", index = n });
                    selectedNote = index;
                    GoTo((int)Station.Review);
                }), true));
            return;
        }
        if (adjustments.Count > 0)
        {
            Add(Explain("Apply or reset photo adjustments first."),
                ActionButton("Review photo", () => InspectPhotoAsync(adjustments.Keys.First()), true));
            return;
        }
        if (state.GetProperty("blocker").GetString() is string blocker)
        {
            Add(Explain(blocker), ActionButton("Review layers", () => { GoTo((int)Station.Layers); return Task.CompletedTask; }, true));
            return;
        }
        var name = new TextBox { Header = "New file name (without .pdf)", Text = newName, MaxLength = 180 };
        name.TextChanged += (_, _) => newName = name.Text;
        Add(Explain("The output preserves page text. Combined or reordered copies include original filenames in labels and bookmarks, but not folder paths. Some document-level links and tags may not survive."),
            name, ActionButton("Choose folder and save…", () => RunAsync(async () =>
            {
                var file = name.Text.Trim();
                if (file.Length == 0 || file.EndsWith('.') || file.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0)
                    throw new InvalidOperationException("Enter a new name without a path.");
                if (!file.EndsWith(".pdf", StringComparison.OrdinalIgnoreCase)) file += ".pdf";
                if (await OpenFolderAsync() is not string folder) return;
                var path = Path.Combine(folder, file);
                await CallAsync(new { op = "save", path });
                modified = false;
                Notify($"Saved {path}. Review the new copy before sharing.", InfoBarSeverity.Success);
            }), true), Explain("Existing files are never replaced. Closing the window discards the in-memory session."));
    }
}
