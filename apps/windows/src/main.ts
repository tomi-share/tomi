import { mount } from "svelte";
import "./app.css";
import App from "./App.svelte";
import { locale } from "./lib/i18n";
import { theme } from "./lib/theme.svelte";

const target = document.getElementById("app");
if (!target) throw new Error("#app not found");

// The language the interface is written in, for the screen reader (which otherwise reads every
// language with the rules of the one named in the page), the fonts and the spell checker.
document.documentElement.lang = locale;

// The theme is on <html> before the first paint.
theme.start();

export default mount(App, { target });
