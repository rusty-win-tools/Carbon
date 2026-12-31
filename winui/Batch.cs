using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private Task InspectPhotoAsync(int index) => RunAsync(async () =>
    {
        if (index < 0 || index >= PhotoCount) throw new InvalidOperationException("Choose a queued photo.");
        batchProgress.Text = $"Matching photo {index + 1} of {PhotoCount}…";
        await ReceiveAsync(new { op = "inspect", index });
        selectedLayer = SavedLayers + index;
        GoTo((int)Station.Match);
    });

    private Task MatchBatchAsync() => RunAsync(async () =>
    {
        stopBatch = false;
        cancelBatch.Visibility = Visibility.Visible;
        int completed = 0;
        var errors = new List<string>();
        for (int i = 0; !stopBatch && i < PhotoCount; i++)
        {
            if (Photo(i).GetProperty("status").GetString() != "Waiting") continue;
            batchProgress.Text = $"Matching {i + 1} of {PhotoCount} · {Photo(i).GetProperty("name")}";
            try
            {
                await ReceiveAsync(new { op = "inspect", index = i });
                completed++;
            }
            catch (PreviewException e) when (!e.Disconnected)
            {
                errors.Add($"{Photo(i).GetProperty("name")}: {e.Message}");
            }
        }
        int unresolved = Enumerable.Range(0, PhotoCount).FirstOrDefault(i =>
            Photo(i).GetProperty("status").GetString() is "Check match" or "No ink" or "Waiting", -1);
        selectedLayer = SavedLayers + Math.Max(0, unresolved);
        GoTo((int)Station.Layers);
        string message = $"{(stopBatch ? "Stopped. " : "")}Matched {completed} photo(s). Check flagged layers before saving.";
        if (errors.Count > 0)
            Notify($"{message} {errors.Count} waiting: {errors[0]}", InfoBarSeverity.Warning);
        else Notify(message);
    });

    private Task RemovePhotoAsync(int index) => RunAsync(async () =>
    {
        if (index < 0 || index >= (LoadedPdf ? PhotoCount : Waiting)) throw new InvalidOperationException("Choose a photo.");
        string? name = LoadedPdf ? Photo(index).GetProperty("name").GetString() : state.GetProperty("waiting")[index].GetString();
        if (!await ConfirmAsync("Remove this photo?", $"Remove “{name}” and its adjustments from this session? Neither source file will change.", "Remove")) return;
        await ReceiveAsync(new { op = "discard", index });
        adjustments.Remove(index);
        foreach (var pair in adjustments.Where(p => p.Key > index).OrderBy(p => p.Key).ToArray())
        {
            adjustments.Remove(pair.Key);
            adjustments[pair.Key - 1] = pair.Value;
        }
        modified = LoadedPdf || Waiting > 0;
        GoTo((int)Station.Layers);
    });

    private Task SetLayerAsync(int index, string mode) => EditAsync(new { op = "layer", index, mode });

    private StackPanel LayerButtons(int index)
    {
        var buttons = Strip();
        foreach (string mode in new[] { "Show", "Hide", "Omit" })
            buttons.Children.Add(ActionButton(mode, () => SetLayerAsync(index, mode), mode == Layers[index].GetProperty("mode").GetString()));
        return buttons;
    }

    private void BuildBatch()
    {
        if (PhotoCount > 0)
        {
            int waiting = Enumerable.Range(0, PhotoCount).Count(i => Photo(i).GetProperty("status").GetString() == "Waiting");
            int eligible = Enumerable.Range(0, PhotoCount).Count(i => Photo(i).GetProperty("status").GetString() == "Matched");
            if (waiting > 0) Add(ActionButton($"Match waiting photos ({waiting})", MatchBatchAsync, true));
            if (eligible > 0 && adjustments.Count == 0)
            {
                Add(ActionButton($"Accept unflagged matches ({eligible})…", () => RunAsync(async () =>
                {
                    if (!await ConfirmAsync("Accept these matches?",
                        $"Include {eligible} automatic matches at or above {state.GetProperty("cutoff")}% confidence. Manual placements, blank masks and heavy ink still need individual review. Confidence is not proof of an accurate match.",
                        "Accept matches")) return;
                    await ReceiveAsync(new { op = "accept_matches", count = eligible });
                    modified = true;
                })));
            }
        }
        selectedLayer = Math.Clamp(selectedLayer, 0, Layers.GetArrayLength() - 1);
        var list = new ListView { MaxHeight = 234 };
        AutomationProperties.SetName(list, "Current photo batch and saved PDF layers");
        for (int i = 0; i < Layers.GetArrayLength(); i++)
        {
            var layer = Layers[i];
            var page = layer.GetProperty("page");
            string position = page.ValueKind == JsonValueKind.Number ? $"p. {page.GetInt32() + 1} · " : "";
            string status = layer.GetProperty("status").GetString() ?? "";
            string score = "";
            if (layer.TryGetProperty("confidence", out var confidence) && confidence.ValueKind == JsonValueKind.Number)
                score = layer.GetProperty("manual").GetBoolean() ? "Manual · " : $"{confidence.GetDouble():P0} · ";
            var item = new StackPanel { Spacing = 3, Margin = new Thickness(0, 4, 0, 4), MaxWidth = 244 };
            item.Children.Add(Label($"{i + 1} · {layer.GetProperty("name")}"));
            if (layer.TryGetProperty("photo", out var photo))
            {
                int index = photo.GetInt32(), layerIndex = i;
                if (adjustments.ContainsKey(index)) status = "Apply edits";
                var menu = new MenuFlyout();
                void AddCommand(string label, Func<Task> command)
                {
                    var entry = new MenuFlyoutItem { Text = label };
                    entry.Click += async (_, _) => await GuardAsync(command);
                    menu.Items.Add(entry);
                }
                AddCommand("Match & refine", () => InspectPhotoAsync(index));
                string mode = layer.GetProperty("mode").GetString() == "Show" ? "Hide" : "Show";
                AddCommand($"{mode} layer", () => SetLayerAsync(layerIndex, mode));
                AddCommand("Remove photo…", () => RemovePhotoAsync(index));
                item.ContextFlyout = menu;
            }
            item.Children.Add(Explain($"{position}{score}{layer.GetProperty("mode")} · {status}"));
            list.Items.Add(item);
        }
        list.SelectedIndex = selectedLayer;
        list.Loaded += (_, _) => { if (list.SelectedItem != null) list.ScrollIntoView(list.SelectedItem); };
        list.SelectionChanged += async (_, _) =>
        {
            if (list.SelectedIndex < 0 || list.SelectedIndex == selectedLayer) return;
            selectedLayer = list.SelectedIndex;
            if (Layers[selectedLayer].GetProperty("page") is { ValueKind: JsonValueKind.Number } page)
                await GuardAsync(() => JumpAsync(page.GetInt32()));
            else RenderWorkspace();
        };
        var current = Layers[selectedLayer];
        Add(list, Explain(current.GetProperty("name").GetString() ?? ""), LayerButtons(selectedLayer));
        if (current.TryGetProperty("photo", out var input))
        {
            int index = input.GetInt32();
            Add(Strip(ActionButton("Match & refine", () => InspectPhotoAsync(index), true),
                ActionButton("Remove…", () => RemovePhotoAsync(index))));
        }
        if (current.GetProperty("page") is { ValueKind: JsonValueKind.Number } target)
            Add(ActionButton("Review page", () => EditAsync(new { op = "page", index = target.GetInt32() }, false, Station.Review)));
        if (PhotoCount == 0) return;
        var cutoff = new Slider { Header = "Check matches below (%)", Minimum = 0, Maximum = 100, StepFrequency = 1,
            Value = state.GetProperty("cutoff").GetInt32() };
        var apply = ActionButton($"Apply cutoff · {cutoff.Value}%", () =>
            EditAsync(new { op = "cutoff", percent = (int)cutoff.Value }, false));
        cutoff.ValueChanged += (_, _) => apply.Content = $"Apply cutoff · {cutoff.Value}%";
        Add(cutoff, apply, Explain("Confidence estimates similarity, not accuracy. Manually placed or heavily marked sheets always require review."));
    }
}
