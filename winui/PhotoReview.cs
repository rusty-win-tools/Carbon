using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private sealed record Adjustments(double Page, double[][] Corners, bool Refine, int Threshold, int Guard, bool Color);
    private readonly Dictionary<int, Adjustments> adjustments = [];
    private Func<Task>? applyPlacement;
    private static readonly string[] PhotoViews = ["overlay", "ink", "original", "aligned", "photo"];

    private static StackPanel SliderField(string title, Slider slider)
    {
        AutomationProperties.SetName(slider, title);
        var value = RustyUi.Cell($"{slider.Value:0}", numeric: true);
        slider.ValueChanged += (_, _) => value.Text = $"{slider.Value:0}";
        var header = RustyUi.Cells((RustyUi.Cell(title), 3), (value, 1));
        return new StackPanel { Children = { header, slider } };
    }

    private void BuildMatch()
    {
        int index = ActivePhoto;
        adjustments.TryGetValue(index, out var pending);
        var compare = new ComboBox
        {
            ItemsSource = new[] { "Overlay", "Ink alone", "Original PDF", "Aligned print", "Photo & corners" },
            SelectedIndex = Array.IndexOf(PhotoViews, ViewKind), MinWidth = 146
        };
        AutomationProperties.SetName(compare, "Photo comparison view");
        ToolTipService.SetToolTip(compare, "Use keys 1–5 to change the comparison view");
        compare.SelectionChanged += async (_, _) =>
        {
            if (compare.SelectedIndex >= 0 && PhotoViews[compare.SelectedIndex] != ViewKind)
                await GuardAsync(() => EditAsync(new { op = "preview", view = PhotoViews[compare.SelectedIndex] }, false));
        };
        ViewToolbar(compare, Draft.GetProperty("name").GetString() ?? "Photograph");
        var photos = new ComboBox
        {
            Header = $"Photo {index + 1} of {PhotoCount}", HorizontalAlignment = HorizontalAlignment.Stretch,
            ItemsSource = Enumerable.Range(0, PhotoCount).Select(i => $"{i + 1} · {Photo(i).GetProperty("status")} · {Photo(i).GetProperty("name")}").ToArray(),
            SelectedIndex = index
        };
        photos.SelectionChanged += async (_, _) =>
        {
            if (photos.SelectedIndex >= 0 && photos.SelectedIndex != ActivePhoto)
                await GuardAsync(() => InspectPhotoAsync(photos.SelectedIndex));
        };
        var first = IconButton("\uE76B", "Previous photo (Page Up)");
        var next = IconButton("\uE76C", "Next photo (Page Down)");
        first.IsEnabled = index > 0;
        next.IsEnabled = index + 1 < PhotoCount;
        first.Click += async (_, _) => await GuardAsync(() => InspectPhotoAsync(index - 1));
        next.Click += async (_, _) => await GuardAsync(() => InspectPhotoAsync(index + 1));
        Add(photos, RustyUi.Toolbar(Strip(first, next), ActionButton("Layers", () => { GoTo((int)Station.Layers); return Task.CompletedTask; }),
            ActionButton("Remove…", () => RemovePhotoAsync(index))));

        var coverage = Draft.GetProperty("coverage").GetDouble();
        var confidence = Draft.GetProperty("match").GetDouble();
        int target = Draft.GetProperty("target").GetInt32();
        var status = Draft.GetProperty("manual").GetBoolean() ? "Manual" : $"{confidence:P0}";
        Add(Summary(("Output page", $"{target + 1}"), ("Match", status), ("Ink coverage", $"{coverage:P2}")),
            Explain(Pages[target].GetString() ?? ""), Explain("Compare the overlay and ink alone. Hidden or missed printing is not redaction."));
        if (coverage == 0) Add(Explain("No ink detected. Try lowering the threshold."));
        else if (Draft.GetProperty("manual").GetBoolean() || confidence * 100 < state.GetProperty("cutoff").GetInt32() || coverage > .055)
            Add(Explain("Check carefully: manual placement, uncertain match or printed content may remain."));
        Add(LayerButtons(SavedLayers + index));

        bool ready = Draft.GetProperty("checked").GetBoolean();
        bool omitted = Draft.GetProperty("mode").GetString() == "Omit";
        var confirmed = new CheckBox { Content = ready ? "Layer checked" : "I checked this layer",
            IsChecked = ready, IsEnabled = !ready && !omitted && coverage > 0 };
        var accept = ActionButton("Accept & continue", () => RunAsync(async () =>
        {
            await ReceiveAsync(new { op = "accept", @checked = confirmed.IsChecked == true });
            modified = true;
            int remaining = Enumerable.Range(1, PhotoCount).Select(n => (n + index) % PhotoCount)
                .FirstOrDefault(i => Photo(i).GetProperty("status").GetString() is not ("Ready" or "Omitted"), -1);
            if (remaining < 0) GoTo((int)Station.Review);
            else
            {
                selectedLayer = SavedLayers + remaining;
                await ReceiveAsync(new { op = "inspect", index = remaining });
                GoTo((int)Station.Match);
            }
        }), true);
        accept.IsEnabled = false;
        confirmed.Checked += (_, _) => accept.IsEnabled = coverage > 0 && !omitted;
        confirmed.Unchecked += (_, _) => accept.IsEnabled = false;
        if (!omitted)
        {
            Add(confirmed);
            if (!ready) Add(accept);
        }

        var page = new NumberBox { Header = "Output page", Minimum = 1, Maximum = Count, Value = pending?.Page ?? target + 1, MinWidth = 0 };
        var refine = new CheckBox { Content = "Refine using print", IsChecked = pending?.Refine ?? Draft.GetProperty("refine").GetBoolean() };
        var threshold = new Slider { Minimum = 10, Maximum = 220, StepFrequency = 1, Value = pending?.Threshold ?? Draft.GetProperty("threshold").GetDouble() };
        var guard = new Slider { Minimum = 0, Maximum = 9, StepFrequency = 1, Value = pending?.Guard ?? Draft.GetProperty("guard").GetDouble() };
        var color = new CheckBox { Content = "Colored ink only", IsChecked = pending?.Color ?? Draft.GetProperty("color").GetBoolean() };
        var corners = pending?.Corners ?? Draft.GetProperty("corners").EnumerateArray()
            .Select(point => new[] { point[0].GetDouble(), point[1].GetDouble() }).ToArray();
        var changed = Explain("The preview still shows the last match. Apply or reset these adjustments before saving.");
        changed.Visibility = Visibility.Collapsed;
        void Pending()
        {
            adjustments[index] = new(page.Value, corners, refine.IsChecked == true, (int)threshold.Value, (int)guard.Value, color.IsChecked == true);
            confirmed.IsChecked = false;
            confirmed.IsEnabled = false;
            accept.IsEnabled = false;
            changed.Visibility = Visibility.Visible;
            UpdateBadge();
        }
        if (pending != null) Pending();
        page.ValueChanged += (_, _) => Pending();
        threshold.ValueChanged += (_, _) => Pending();
        guard.ValueChanged += (_, _) => Pending();
        color.Click += (_, _) => Pending();
        refine.Click += (_, _) => Pending();
        refine.VerticalAlignment = VerticalAlignment.Bottom;
        Add(Heading("Alignment"), changed, RustyUi.Cells((page, 1), (refine, 1.45)));
        if (Draft.GetProperty("alternative") is { ValueKind: JsonValueKind.Number } second)
            Add(ActionButton($"Try second match · p. {second.GetInt32() + 1}", () =>
            {
                page.Value = second.GetInt32() + 1;
                return Task.CompletedTask;
            }));
        if (ViewKind == "photo")
        {
            string[] labels = ["TL", "TR", "BR", "BL"];
            var corner = new ComboBox
            {
                Header = "Corner to reposition", ItemsSource = new[] { "Top left", "Top right", "Bottom right", "Bottom left" },
                SelectedIndex = 0, HorizontalAlignment = HorizontalAlignment.Stretch
            };
            redrawPins = () =>
            {
                pins.Children.Clear();
                for (int i = 0; i < corners.Length; i++) Pin(corners[i][0], corners[i][1], labels[i], corner.SelectedIndex == i);
            };
            imageClick = (x, y) =>
            {
                if (corner.SelectedIndex < 0) return;
                corners[corner.SelectedIndex] = [x, y];
                Pending();
                corner.SelectedIndex = (corner.SelectedIndex + 1) % 4;
            };
            cornerAt = (x, y) => Array.FindIndex(corners, c => Math.Abs(x - c[0]) * PictureBounds().Width <= 18
                && Math.Abs(y - c[1]) * PictureBounds().Height <= 18);
            moveCorner = (i, x, y) =>
            {
                corner.SelectedIndex = i;
                corners[i] = [x, y];
                Pending();
                redrawPins?.Invoke();
            };
            corner.SelectionChanged += (_, _) => redrawPins?.Invoke();
            redrawPins();
            Add(corner, Explain("Drag each labeled corner to the print or click a new position. Continue clockwise, then apply."),
                RustyUi.Toolbar(ActionButton("Turn labels", () =>
                {
                    corners = [corners[1], corners[2], corners[3], corners[0]];
                    Pending();
                    redrawPins?.Invoke();
                    return Task.CompletedTask;
                }), ActionButton("Full frame", () =>
                {
                    corners = [[0, 0], [1, 0], [1, 1], [0, 1]];
                    Pending();
                    redrawPins?.Invoke();
                    return Task.CompletedTask;
                })));
        }
        else Add(ActionButton("Edit photo corners", () => EditAsync(new { op = "preview", view = "photo" }, false)));

        Task AlignAsync(bool automatic) => RunAsync(async () =>
        {
            if (!automatic && (!double.IsFinite(page.Value) || page.Value != Math.Truncate(page.Value)))
                throw new InvalidOperationException("Choose a whole page number.");
            await ReceiveAsync(new
            {
                op = "align", target = automatic ? (int?)null : (int)page.Value - 1,
                corners, refine = automatic || refine.IsChecked == true, threshold = (int)threshold.Value,
                guard = (int)guard.Value, color = color.IsChecked == true
            });
            adjustments.Remove(index);
            modified = true;
        });
        applyPlacement = () => AlignAsync(false);
        var apply = ActionButton("Apply adjustments", applyPlacement, true);
        ToolTipService.SetToolTip(apply, "Apply adjustments (Enter)");
        Add(SliderField("Ink threshold", threshold), SliderField("Print guard (px)", guard), color,
            RustyUi.Toolbar(apply, ActionButton("Reset edits", () =>
            {
                adjustments.Remove(index);
                RenderWorkspace();
                return Task.CompletedTask;
            })),
            ActionButton("Re-match across all pages", () => AlignAsync(true)),
            Explain("Raise threshold to reject shadows or increase print guard to suppress doubled text. Only accepted layers are saved."));
    }
}
