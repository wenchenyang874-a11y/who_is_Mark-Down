using WhoIsMarkdown.App.Services;
using Xunit;

namespace WhoIsMarkdown.App.Tests;

public sealed class PreviewLinkLaunchTests
{
    [Theory]
    [InlineData("https://example.com/path")]
    [InlineData("http://example.com/path")]
    [InlineData("mailto:user@example.com")]
    [InlineData("file:///C:/Temp/document.md")]
    [InlineData("data:text/html,hello")]
    [InlineData("wimd-custom:open?value=1")]
    public void TryCreateLinkLaunchUri_AllAbsoluteSchemes_AreAccepted(string value)
    {
        Assert.True(PreviewWebViewService.TryCreateLinkLaunchUri(value, out Uri? uri));
        Assert.Equal(value, uri!.AbsoluteUri);
    }

    [Theory]
    [InlineData("")]
    [InlineData("relative/path.md")]
    [InlineData("#section")]
    public void TryCreateLinkLaunchUri_NonAbsoluteValue_IsRejected(string value)
    {
        Assert.False(PreviewWebViewService.TryCreateLinkLaunchUri(value, out _));
    }
}
