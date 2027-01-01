using System.Text.Json;
using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Windows.Foundation;
using Windows.System;
using Windows.UI.Core;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private readonly ScrollViewer viewport = new()
    {
        HorizontalScrollMode = ScrollMode.Enabled, HorizontalScrollBarVisibility = ScrollBarVisibility.Auto,
        VerticalScrollBarVisibility = ScrollBarVisibility.Auto, HorizontalContentAlignment = HorizontalAlignment.Center,
        VerticalContentAlignment = VerticalAlignment.Center
    };
    private double zoom = 1;
    private TextBlock? zoomValue;
    private Func<double, double, int>? cornerAt;
    private Action<int, double, double>? moveCorner;

    private void ConfigureCanvas()
    {
        viewport.Content = preview;
        viewport.SizeChanged += (_, _) => SizePreview();
        pins.PointerWheelChanged += (_, args) =>
        {
            if (busy || raster == null) return;
            var point = args.GetCurrentPoint(pins);
            if (point.Properties.IsHorizontalMouseWheel) return;
            args.Handled = true;
            ChangeZoom(Math.Pow(1.18, point.Properties.MouseWheelDelta / 120.0), point.Position);
        };
        pins.DoubleTapped += (_, _) => ChangeZoom(0);
        int corner = -1;
        uint? pointer = null;
        Point start = default, pan = default;
        pins.PointerPressed += (_, args) =>
        {
            if (busy || raster == null || pointer != null) return;
            var p = args.GetCurrentPoint(pins);
            var bounds = PictureBounds();
            if (!bounds.Contains(p.Position) || bounds.Width <= 0 || bounds.Height <= 0) return;
            corner = p.Properties.IsLeftButtonPressed
                ? cornerAt?.Invoke((p.Position.X - bounds.Left) / bounds.Width, (p.Position.Y - bounds.Top) / bounds.Height) ?? -1
                : -1;
            if (corner < 0 && zoom == 1 || !pins.CapturePointer(args.Pointer)) return;
            pointer = args.Pointer.PointerId;
            start = args.GetCurrentPoint(viewport).Position;
            pan = new Point(viewport.HorizontalOffset, viewport.VerticalOffset);
        };
        pins.PointerMoved += (_, args) =>
        {
            if (pointer != args.Pointer.PointerId) return;
            if (corner >= 0)
            {
                var p = args.GetCurrentPoint(pins).Position;
                var r = PictureBounds();
                if (r.Width > 0 && r.Height > 0)
                    moveCorner?.Invoke(corner, Math.Clamp((p.X - r.Left) / r.Width, 0, 1), Math.Clamp((p.Y - r.Top) / r.Height, 0, 1));
            }
            else
            {
                var p = args.GetCurrentPoint(viewport).Position;
                viewport.ChangeView(Math.Max(0, pan.X + start.X - p.X), Math.Max(0, pan.Y + start.Y - p.Y), null, true);
            }
        };
        pins.PointerReleased += (_, args) =>
        {
            if (pointer == args.Pointer.PointerId) pins.ReleasePointerCapture(args.Pointer);
        };
        pins.PointerCaptureLost += (_, _) => pointer = null;
    }

    private void SizePreview()
    {
        if (viewport.ActualWidth < 10 || viewport.ActualHeight < 10) return;
        preview.Width = viewport.ActualWidth * zoom;
        preview.Height = viewport.ActualHeight * zoom;
    }

    private void ChangeZoom(double factor, Point? center = null)
    {
        var focus = center ?? new Point(viewport.HorizontalOffset + viewport.ActualWidth / 2, viewport.VerticalOffset + viewport.ActualHeight / 2);
        double old = zoom;
        zoom = factor == 0 ? 1 : Math.Clamp(zoom * factor, 1, 8);
        if (zoomValue != null) zoomValue.Text = $"{zoom:P0}";
        SizePreview();
        DispatcherQueue.TryEnqueue(() => viewport.ChangeView(
            Math.Max(0, focus.X * zoom / old - viewport.ActualWidth / 2),
            Math.Max(0, focus.Y * zoom / old - viewport.ActualHeight / 2), null, true));
    }

    private StackPanel ZoomControls()
    {
        var smaller = IconButton("\uE71F", "Zoom out");
        var fit = IconButton("\uE9A6", "Fit image (double-click canvas)");
        var larger = IconButton("\uE8A3", "Zoom in");
        zoomValue = RustyUi.Cell($"{zoom:P0}", numeric: true);
        zoomValue.MinWidth = 48;
        ToolTipService.SetToolTip(zoomValue, "Zoom relative to fit image");
        smaller.Click += (_, _) => ChangeZoom(.8);
        fit.Click += (_, _) => ChangeZoom(0);
        larger.Click += (_, _) => ChangeZoom(1.25);
        return Strip(smaller, zoomValue, fit, larger);
    }

    private Task MovePageAsync(int from, int target)
    {
        if (adjustments.Count > 0) throw new InvalidOperationException("Apply or reset outstanding photo adjustments before reordering pages.");
        return EditAsync(new { op = "move", from, target });
    }

    private ListView OrderList()
    {
        var pages = new ListView { MaxHeight = 332, IsItemClickEnabled = true, ItemContainerStyle = StyleFor("ResultItem"),
            CanReorderItems = adjustments.Count == 0, CanDragItems = adjustments.Count == 0, AllowDrop = true };
        AutomationProperties.SetName(pages, "Output order and original page thumbnails");
        var counts = state.GetProperty("notes").EnumerateArray().GroupBy(n => n.GetProperty("page").GetInt32())
            .ToDictionary(group => group.Key, group => group.Count());
        for (int i = 0; i < Count; i++)
        {
            int index = i;
            var thumb = new Image { Width = 48, Height = 60, Stretch = Stretch.Uniform };
            thumb.Loaded += async (_, _) =>
            {
                if (thumb.Source != null || !thumb.IsLoaded || !LoadedPdf || station != Station.Arrange) return;
                await GuardAsync(async () =>
                {
                    var png = await CallAsync(new { op = "thumbnail", index });
                    if (thumb.IsLoaded) thumb.Source = await DecodeAsync(png);
                });
            };
            var name = Pages[i].GetString() ?? "";
            var text = RustyUi.Cell(name);
            text.TextWrapping = TextWrapping.Wrap;
            text.MaxLines = 2;
            var label = new StackPanel { Spacing = 3, VerticalAlignment = VerticalAlignment.Center, Children = { text } };
            var comments = "";
            if (counts.TryGetValue(index, out int count))
            {
                comments = count == 1 ? "1 new comment" : $"{count} new comments";
                label.Children.Add(Caption(comments));
            }
            var item = Row(thumb, label, RustyUi.Cell($"{index + 1}", numeric: true));
            item.Tag = index;
            AutomationProperties.SetName(item, $"Output page {index + 1}, {name}. {comments}");
            pages.Items.Add(item);
        }
        pages.SelectedIndex = PageIndex;
        pages.ItemClick += async (_, args) =>
        {
            if (args.ClickedItem is FrameworkElement { Tag: int i } && i != PageIndex)
                await GuardAsync(() => JumpAsync(i));
        };
        pages.DoubleTapped += (_, _) => GoTo((int)Station.Review);
        pages.KeyDown += async (_, args) =>
        {
            if (args.Key != VirtualKey.Enter || busy || pages.SelectedItem is not FrameworkElement { Tag: int index }) return;
            args.Handled = true;
            await GuardAsync(() => EditAsync(new { op = "page", index }, false, Station.Review));
        };
        pages.DragItemsCompleted += async (_, args) =>
        {
            if (args.Items.FirstOrDefault() is not FrameworkElement { Tag: int from } item) return;
            int target = pages.Items.IndexOf(item);
            if (target >= 0 && from != target) await GuardAsync(() => MovePageAsync(from, target));
        };
        pages.Loaded += (_, _) => { if (pages.SelectedItem != null) pages.ScrollIntoView(pages.SelectedItem); };
        return pages;
    }

    private async void ReviewKeyDown(object sender, KeyRoutedEventArgs args)
    {
        if (!busy && args.Key == VirtualKey.Escape && cancelPinPlacement != null)
        {
            cancelPinPlacement();
            args.Handled = true;
            return;
        }
        if (busy || !LoadedPdf || FocusManager.GetFocusedElement(Root.XamlRoot) is TextBox or NumberBox or ComboBox or Slider) return;
        bool control = InputKeyboardSource.GetKeyStateForCurrentThread(VirtualKey.Control).HasFlag(CoreVirtualKeyStates.Down);
        bool photo = station == Station.Match && Matching;
        int layer = photo ? SavedLayers + ActivePhoto : selectedLayer;
        bool picked = (photo || station == Station.Layers) && layer >= 0 && layer < Layers.GetArrayLength();
        Func<Task>? action = (control, args.Key) switch
        {
            (true, VirtualKey.Left) when station == Station.Arrange && PageIndex > 0 => () => MovePageAsync(PageIndex, PageIndex - 1),
            (true, VirtualKey.Right) when station == Station.Arrange && PageIndex + 1 < Count => () => MovePageAsync(PageIndex, PageIndex + 1),
            (false, VirtualKey.PageUp) when photo && ActivePhoto > 0 => () => InspectPhotoAsync(ActivePhoto - 1),
            (false, VirtualKey.PageDown) when photo && ActivePhoto + 1 < PhotoCount => () => InspectPhotoAsync(ActivePhoto + 1),
            (false, VirtualKey.PageUp) when !photo && PageIndex > 0 => () => JumpAsync(PageIndex - 1),
            (false, VirtualKey.PageDown) when !photo && PageIndex + 1 < Count => () => JumpAsync(PageIndex + 1),
            (false, >= VirtualKey.Number1 and <= VirtualKey.Number5) when photo =>
                () => EditAsync(new { op = "preview", view = PhotoViews[args.Key - VirtualKey.Number1] }, false),
            (false, VirtualKey.Enter) when photo => applyPlacement,
            (false, VirtualKey.Delete) when picked && layer >= SavedLayers => () => RemovePhotoAsync(layer - SavedLayers),
            (false, VirtualKey.H) when picked => () => SetLayerAsync(layer, Layers[layer].GetProperty("mode").GetString() == "Show" ? "Hide" : "Show"),
            _ => null
        };
        if (action == null) return;
        args.Handled = true;
        await GuardAsync(action);
    }
}
