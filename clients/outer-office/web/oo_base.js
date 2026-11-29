// Sets the document's base to the directory the page was loaded from, so one build serves
// at any mount path. The server must redirect a mount path with no trailing slash to one.
// A script file, not inline, so a Content-Security-Policy of `script-src 'self'` allows it.
document.write('<base href="' + location.pathname.replace(/[^/]*$/, '') + '">');
