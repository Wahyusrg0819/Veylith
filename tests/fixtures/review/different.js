function showConfirmation(message) {
  document.getElementById("confirmation").textContent = message;
}
function onSave() {
  showConfirmation("Draf tersimpan.");
}
document.getElementById("save").addEventListener("click", onSave);
