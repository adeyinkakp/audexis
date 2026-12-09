audexis.ui = Object.freeze({
  column: (...children) => ({ type: "column", children }),
  row: (...children) => ({ type: "row", children }),
  text: text => ({ type: "text", text }),
  input: (name, placeholder = "", submit = null) => ({ type: "input", name, placeholder, submit }),
  button: (label, action) => ({ type: "button", label, action }),
  results: () => ({ type: "results" }),
});
