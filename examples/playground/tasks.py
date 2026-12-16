from invoke import task


@task
def clean(c):
    """Remove build output."""
    c.run("echo 'invoke clean'")


@task
def build_docs(c):
    """Build the documentation."""
    c.run("echo 'invoke build-docs'")
